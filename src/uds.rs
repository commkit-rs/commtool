use crate::Result;
use commkit_diag_iso_14229_1::{UdsService, UdsServiceRequest, services::*};

crate::diag::services! {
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
