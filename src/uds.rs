//! Service descriptors and wire validation are shared by IPC, MCP and CLI.
use crate::{
    Result,
    config::{Layer, bytes, hex},
};
use commkit_diag_iso_14229_1::{UdsService, UdsServiceRequest, services::*};
use serde_json::{Value, json};

macro_rules! services {
 ($($sid:literal => $ty:ty, $name:literal, [$($field:literal),*]);+ $(;)?) => {
 pub fn catalog()->Value{json!([$([format!("{:02X}",$sid),$name,$($field),*]),+])}
 fn dispatch(request:&[u8],response:Option<&[u8]>)->Result<bool>{
 match request.first().copied(){
 $(Some($sid)=>validate::<$ty>(request,response),)+
 _=>Err("Unknown service. Use manual entry.".into())
 }}
 }}
services! {
 0x10 => x10_DiagnosticSessionControl, "DiagnosticSessionControl", ["Session:03:1"];
 0x11 => x11_EcuReset, "ECUReset", ["Reset type:01:1"];
 0x14 => x14_ClearDiagnosticInformation, "ClearDiagnosticInformation", ["DTC group:FFFFFF:3","Memory ID::?"];
 0x19 => x19_ReadDtcInformation, "ReadDTCInformation", ["Report type:02:1","Parameters:FF:?"];
 0x22 => x22_ReadDataByIdentifier, "ReadDataByIdentifier", ["DID list:69 6A:d"];
 0x23 => x23_ReadMemoryByAddress, "ReadMemoryByAddress", ["Format:14:1","Address:00000000","Size:01"];
 0x24 => x24_ReadScalingDataByIdentifier, "ReadScalingDataByIdentifier", ["DID:696A:2"];
 0x27 => x27_SecurityAccess, "SecurityAccess", ["Subfunction:01:1","Record::?"];
 0x28 => x28_CommunicationControl, "CommunicationControl", ["Control type:00:1","Communication type:01:1","Node ID::?"];
 0x2A => x2A_ReadDataByPeriodicIdentifier, "ReadDataByPeriodicIdentifier", ["Mode:01:1","Periodic IDs:01:?"];
 0x2C => x2C_DynamicallyDefineDataIdentifier, "DynamicallyDefineDataIdentifier", ["Definition type:03:1","Definition::?"];
 0x2E => x2E_WriteDataByIdentifier, "WriteDataByIdentifier", ["DID:6969:2","Record:00"];
 0x2F => x2F_InputOutputControlByIdentifier, "InputOutputControlByIdentifier", ["DID:6969:2","Control:00:1","State / mask::?"];
 0x31 => x31_RoutineControl, "RoutineControl", ["Control:01:1","Routine ID:0001:2","Options::?"];
 0x34 => x34_RequestDownload, "RequestDownload", ["Data format:00:1","Format:14:1","Address:00000000","Size:01"];
 0x35 => x35_RequestUpload, "RequestUpload", ["Data format:00:1","Format:14:1","Address:00000000","Size:01"];
 0x36 => x36_TransferData, "TransferData", ["Block counter:01:1","Record::?"];
 0x37 => x37_RequestTransferExit, "RequestTransferExit", ["Record::?"];
 0x38 => x38_RequestFileTransfer, "RequestFileTransfer", ["Mode:04:1","Path length:0001:2","Path:41","Parameters:00:?"];
 0x3D => x3D_WriteMemoryByAddress, "WriteMemoryByAddress", ["Format:14:1","Address:00000000","Size:01","Data:00"];
 0x3E => x3E_TesterPresent, "TesterPresent", ["Subfunction:00:1"];
 0x83 => x83_AccessTimingParameter, "AccessTimingParameter", ["Access type:01:1","Record::?"];
 0x84 => x84_SecuredDataTransmission, "SecuredDataTransmission", ["Data:00"];
 0x85 => x85_ControlDtcSetting, "ControlDTCSetting", ["Setting:01:1","Options::?"];
 0x87 => x87_LinkControl, "LinkControl", ["Control type:03:1","Parameters::?"];
}

fn validate<S: UdsService>(request: &[u8], reply: Option<&[u8]>) -> Result<bool> {
    let r = S::request_from(request)
        .map_err(|e| format!("Invalid {:02X} request (NRC {:02X})", S::SID, e.raw()))?;
    if let Some(bytes) = reply {
        let res = S::response_from(bytes).map_err(|_| "Malformed positive response")?;
        return Ok(S::matches_response(&r, &res));
    }
    Ok(r.get_subfunction()
        .is_some_and(|s| s.suppress_pos_rsp_msg_indication_bit()))
}

pub fn encode(sid: &str, fields: &Value) -> Result<Vec<u8>> {
    let catalog = catalog();
    let service = catalog
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v[0] == sid.to_ascii_uppercase())
        .ok_or("Unknown service")?;
    let defs = &service.as_array().unwrap()[2..];
    let values = fields
        .as_array()
        .ok_or("Expected an array of hex fields in catalog order")?;
    if values.len() != defs.len() {
        return Err(format!("Expected {} fields", defs.len()));
    }
    let mut data = bytes(sid)?;
    for (def, v) in defs.iter().zip(values) {
        let mut parts = def.as_str().unwrap().split(':');
        let name = parts.next().unwrap();
        let rule = parts.nth(1).unwrap_or("");
        let b = bytes(v.as_str().ok_or("Use hex strings")?)?;
        if (rule != "?" && b.is_empty())
            || rule.parse::<usize>().is_ok_and(|len| b.len() != len)
            || (rule == "d" && !b.len().is_multiple_of(2))
        {
            return Err(format!("Invalid {name} length"));
        }
        data.extend(b)
    }
    if data.len() > 4095 {
        return Err("Message too long".into());
    }
    dispatch(&data, None)?;
    Ok(data)
}

#[derive(Debug)]
pub struct Exchange {
    pub id: u64,
    pub data: Vec<u8>,
    pub typed: bool,
    pub periodic: bool,
    suppressed: bool,
    pending: bool,
    deadline: u64,
    limit: u64,
}
impl Exchange {
    pub fn new(id: u64, data: Vec<u8>, typed: bool, periodic: bool) -> Result<Self> {
        if data.is_empty() {
            return Err("Empty diagnostic request".into());
        }
        let validation = dispatch(&data, None);
        let suppressed = if typed {
            validation?
        } else {
            validation.unwrap_or(false)
        };
        Ok(Self {
            id,
            data,
            typed,
            periodic,
            suppressed,
            pending: false,
            deadline: 0,
            limit: 0,
        })
    }
    pub fn transmitted(&mut self, at: u64, cfg: &Layer) {
        self.limit = at + u64::from(cfg.timeout_ms) * 1000;
        self.deadline = self
            .limit
            .min(at + u64::from(cfg.no_response_timeout_ms) * 1000);
    }
    pub fn expired(&self, at: u64) -> Option<&'static str> {
        if self.deadline == 0 || at < self.deadline {
            return None;
        }
        Some(if self.pending {
            "timeout"
        } else if self.suppressed {
            "suppressed"
        } else {
            "no_response"
        })
    }
    // Ignore unrelated traffic. NRC 78 never moves the absolute deadline.
    pub fn accept(&mut self, reply: &[u8]) -> Option<&'static str> {
        if self.deadline == 0 {
            return None;
        }
        let sid = self.data[0];
        if reply.len() == 3 && reply[..2] == [0x7f, sid] {
            if reply[2] == 0x78 {
                self.deadline = self.limit;
                self.pending = true;
                return Some("pending");
            }
            return Some("negative");
        }
        if reply.first() != Some(&sid.wrapping_add(0x40)) {
            return None;
        }
        if self.typed {
            match dispatch(&self.data, Some(reply)) {
                Ok(false) => return None,
                Err(_) => return Some("invalid"),
                _ => {}
            }
        }
        Some("positive")
    }
    pub fn result(&self, status: &str, reply: &[u8]) -> Value {
        json!({"request":self.id,"status":status,"data":hex(reply),"periodic":self.periodic})
    }
}
