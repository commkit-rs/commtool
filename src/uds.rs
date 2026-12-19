use crate::Result;
use commkit_diag_iso_14229_1::{UdsService, UdsServiceRequest, services::*};

use crate::diag::Rule::*;
crate::diag::services! {
 0x10 => x10_DiagnosticSessionControl, "DiagnosticSessionControl", [("Session", "03", Fixed(1))] => |req| x10_DiagnosticSessionControlResponse {subfunction:req.subfunction,session_parameter_record:None};
 0x11 => x11_EcuReset, "ECUReset", [("Reset type", "01", Fixed(1))];
 0x14 => x14_ClearDiagnosticInformation, "ClearDiagnosticInformation", [("DTC group", "FFFFFF", Fixed(3)),("Memory ID", "", OptionalBytes)] => |_req| x14_ClearDiagnosticInformationResponse;
 0x19 => x19_ReadDtcInformation, "ReadDTCInformation", [("Report type", "02", Fixed(1)),("Parameters", "FF", OptionalBytes)];
 0x22 => x22_ReadDataByIdentifier, "ReadDataByIdentifier", [("DID list", "69 6A", Dids)];
 0x23 => x23_ReadMemoryByAddress, "ReadMemoryByAddress", [("Format", "14", Fixed(1)),("Address", "00000000", Address(1)),("Size", "01", Size(1))];
 0x24 => x24_ReadScalingDataByIdentifier, "ReadScalingDataByIdentifier", [("DID", "696A", Fixed(2))];
 0x27 => x27_SecurityAccess, "SecurityAccess", [("Subfunction", "01", Fixed(1)),("Record", "", OptionalBytes)];
 0x28 => x28_CommunicationControl, "CommunicationControl", [("Control type", "00", Fixed(1)),("Communication type", "01", Fixed(1)),("Node ID", "", OptionalBytes)];
 0x2A => x2A_ReadDataByPeriodicIdentifier, "ReadDataByPeriodicIdentifier", [("Mode", "01", Fixed(1)),("Periodic IDs", "01", OptionalBytes)];
 0x2C => x2C_DynamicallyDefineDataIdentifier, "DynamicallyDefineDataIdentifier", [("Definition type", "03", Fixed(1)),("Definition", "", OptionalBytes)];
 0x2E => x2E_WriteDataByIdentifier, "WriteDataByIdentifier", [("DID", "6969", Fixed(2)),("Record", "00", Bytes)] => |req| x2E_WriteDataByIdentifierResponse {data_identifier:req.data_identifier};
 0x2F => x2F_InputOutputControlByIdentifier, "InputOutputControlByIdentifier", [("DID", "6969", Fixed(2)),("Control", "00", Fixed(1)),("State / mask", "", OptionalBytes)];
 0x31 => x31_RoutineControl, "RoutineControl", [("Control", "01", Fixed(1)),("Routine ID", "0001", Fixed(2)),("Options", "", OptionalBytes)];
 0x34 => x34_RequestDownload, "RequestDownload", [("Data format", "00", Fixed(1)),("Format", "14", Fixed(1)),("Address", "00000000", Address(2)),("Size", "01", Size(2))];
 0x35 => x35_RequestUpload, "RequestUpload", [("Data format", "00", Fixed(1)),("Format", "14", Fixed(1)),("Address", "00000000", Address(2)),("Size", "01", Size(2))];
 0x36 => x36_TransferData, "TransferData", [("Block counter", "01", Fixed(1)),("Record", "", OptionalBytes)];
 0x37 => x37_RequestTransferExit, "RequestTransferExit", [("Record", "", OptionalBytes)];
 0x38 => x38_RequestFileTransfer, "RequestFileTransfer", [("Mode", "04", Fixed(1)),("Path length", "0001", Fixed(2)),("Path", "41", Path),("Parameters", "00", OptionalBytes)];
 0x3D => x3D_WriteMemoryByAddress, "WriteMemoryByAddress", [("Format", "14", Fixed(1)),("Address", "00000000", Address(1)),("Size", "01", Size(1)),("Data", "00", Bytes)];
 0x3E => x3E_TesterPresent, "TesterPresent", [("Subfunction", "00", Fixed(1))] => |_req| x3E_TesterPresentResponse::new();
 0x83 => x83_AccessTimingParameter, "AccessTimingParameter", [("Access type", "01", Fixed(1)),("Record", "", OptionalBytes)];
 0x84 => x84_SecuredDataTransmission, "SecuredDataTransmission", [("Data", "00", Bytes)];
 0x85 => x85_ControlDtcSetting, "ControlDTCSetting", [("Setting", "01", Fixed(1)),("Options", "", OptionalBytes)];
 0x87 => x87_LinkControl, "LinkControl", [("Control type", "03", Fixed(1)),("Parameters", "", OptionalBytes)];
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
