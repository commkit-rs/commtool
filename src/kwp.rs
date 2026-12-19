use crate::Result;
use commkit_diag_iso_14230_3::{KwpService, KwpServiceRequest, services::*};

use crate::diag::Rule::*;
crate::diag::services! {
 0x10 => x10_StartDiagnosticSession, "StartDiagnosticSession", [("Diagnostic mode", "81", Fixed(1))] => |req| x10_StartDiagnosticSessionResponse {diagnostic_mode:Some(req.diagnostic_mode)};
 0x11 => x11_EcuReset, "ECUReset", [("Reset mode", "01", OptionalByte)];
 0x12 => x12_ReadFreezeFrameData, "ReadFreezeFrameData", [("Frame number", "01", Fixed(1)), ("Access method and ID", "", OptionalBytes)];
 0x13 => x13_ReadDiagnosticTroubleCodes, "ReadDiagnosticTroubleCodes", [("DTC group", "", OptionalBytes)];
 0x14 => x14_ClearDiagnosticInformation, "ClearDiagnosticInformation", [("Group", "", OptionalBytes)];
 0x17 => x17_ReadStatusOfDiagnosticTroubleCodes, "ReadStatusOfDiagnosticTroubleCodes", [("DTC group", "", OptionalBytes)];
 0x18 => x18_ReadDiagnosticTroubleCodesByStatus, "ReadDiagnosticTroubleCodesByStatus", [("Status and group", "FF", Bytes)];
 0x1A => x1A_ReadEcuIdentification, "ReadECUIdentification", [("Identification option", "80", OptionalByte)];
 0x20 => x20_StopDiagnosticSession, "StopDiagnosticSession", [];
 0x21 => x21_ReadDataByLocalIdentifier, "ReadDataByLocalIdentifier", [("Local ID", "01", Fixed(1)), ("Transmission mode", "", OptionalByte), ("Max responses", "", OptionalByte)];
 0x22 => x22_ReadDataByCommonIdentifier, "ReadDataByCommonIdentifier", [("Common ID", "696A", Fixed(2)), ("Transmission mode", "", OptionalByte), ("Max responses", "", OptionalByte)];
 0x23 => x23_ReadMemoryByAddress, "ReadMemoryByAddress", [("Address", "000000", Fixed(3)), ("Size", "01", Fixed(1)), ("Transmission mode", "", OptionalByte), ("Max responses", "", OptionalByte)];
 0x26 => x26_SetDataRates, "SetDataRates", [("Slow", "FF", Fixed(1)), ("Medium", "FF", Fixed(1)), ("Fast", "FF", Fixed(1))];
 0x27 => x27_SecurityAccess, "SecurityAccess", [("Access mode", "01", Fixed(1)), ("Key", "", OptionalBytes)];
 0x2C => x2C_DynamicallyDefineLocalIdentifier, "DynamicallyDefineLocalIdentifier", [("Dynamic ID", "F0", Fixed(1)), ("Definitions", "04", Bytes)];
 0x2E => x2E_WriteDataByCommonIdentifier, "WriteDataByCommonIdentifier", [("Common ID", "6969", Fixed(2)), ("Record", "00", Bytes)] => |req| x2E_WriteDataByCommonIdentifierResponse {record_common_identifier:req.record_common_identifier};
 0x2F => x2F_InputOutputControlByCommonIdentifier, "InputOutputControlByCommonIdentifier", [("Common ID", "0001", Fixed(2)), ("Options", "", OptionalBytes)];
 0x30 => x30_InputOutputControlByLocalIdentifier, "InputOutputControlByLocalIdentifier", [("Local ID", "01", Fixed(1)), ("Options", "", OptionalBytes)];
 0x31 => x31_StartRoutineByLocalIdentifier, "StartRoutineByLocalIdentifier", [("Routine ID", "01", Fixed(1)), ("Entry options", "", OptionalBytes)];
 0x32 => x32_StopRoutineByLocalIdentifier, "StopRoutineByLocalIdentifier", [("Routine ID", "01", Fixed(1)), ("Exit options", "", OptionalBytes)];
 0x33 => x33_RequestRoutineResultsByLocalIdentifier, "RequestRoutineResultsByLocalIdentifier", [("Routine ID", "01", Fixed(1))];
 0x34 => x34_RequestDownload, "RequestDownload", [("Parameters", "", OptionalBytes)];
 0x35 => x35_RequestUpload, "RequestUpload", [("Parameters", "", OptionalBytes)];
 0x36 => x36_TransferData, "TransferData", [("Parameters", "", OptionalBytes)];
 0x37 => x37_RequestTransferExit, "RequestTransferExit", [("Parameters", "", OptionalBytes)];
 0x38 => x38_StartRoutineByAddress, "StartRoutineByAddress", [("Address", "000001", Fixed(3)), ("Entry options", "", OptionalBytes)];
 0x39 => x39_StopRoutineByAddress, "StopRoutineByAddress", [("Address", "000001", Fixed(3)), ("Exit options", "", OptionalBytes)];
 0x3A => x3A_RequestRoutineResultsByAddress, "RequestRoutineResultsByAddress", [("Address", "000001", Fixed(3))];
 0x3B => x3B_WriteDataByLocalIdentifier, "WriteDataByLocalIdentifier", [("Local ID", "01", Fixed(1)), ("Record", "00", Bytes)];
 0x3D => x3D_WriteMemoryByAddress, "WriteMemoryByAddress", [("Address", "000000", Fixed(3)), ("Size", "01", Fixed(1)), ("Data", "00", Bytes)];
 0x3E => x3E_TesterPresent, "TesterPresent", [("Response required", "01", OptionalByte)] => |_req| x3E_TesterPresentResponse;
 0x80 => x80_EscapeCode, "EscapeCode", [("Manufacturer SID", "01", Fixed(1)), ("Record", "", OptionalBytes)];
}

fn validate<S: KwpService>(request: &[u8], reply: Option<&[u8]>) -> Result<bool> {
    let req = S::request_from(request)
        .map_err(|e| format!("Invalid {:02X} request (NRC {:02X})", S::SID, e.raw()))?;
    if let Some(bytes) = reply {
        let res = S::response_from(bytes).map_err(|_| "Malformed positive response")?;
        return Ok(S::matches_response(&req, &res));
    }
    Ok(req.suppresses_response())
}
