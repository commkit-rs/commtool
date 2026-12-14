use crate::Result;
use commkit_diag_iso_14230_3::{KwpService, KwpServiceRequest, services::*};

crate::diag::services! {
 0x10 => x10_StartDiagnosticSession, "StartDiagnosticSession", ["Diagnostic mode:81:1"];
 0x11 => x11_EcuReset, "ECUReset", ["Reset mode:01:?1"];
 0x12 => x12_ReadFreezeFrameData, "ReadFreezeFrameData", ["Frame number:01:1", "Access method and ID::?"];
 0x13 => x13_ReadDiagnosticTroubleCodes, "ReadDiagnosticTroubleCodes", ["DTC group::?"];
 0x14 => x14_ClearDiagnosticInformation, "ClearDiagnosticInformation", ["Group::?"];
 0x17 => x17_ReadStatusOfDiagnosticTroubleCodes, "ReadStatusOfDiagnosticTroubleCodes", ["DTC group::?"];
 0x18 => x18_ReadDiagnosticTroubleCodesByStatus, "ReadDiagnosticTroubleCodesByStatus", ["Status and group:FF"];
 0x1A => x1A_ReadEcuIdentification, "ReadECUIdentification", ["Identification option:80:?1"];
 0x20 => x20_StopDiagnosticSession, "StopDiagnosticSession", [];
 0x21 => x21_ReadDataByLocalIdentifier, "ReadDataByLocalIdentifier", ["Local ID:01:1", "Transmission mode::?1", "Max responses::?1"];
 0x22 => x22_ReadDataByCommonIdentifier, "ReadDataByCommonIdentifier", ["Common ID:696A:2", "Transmission mode::?1", "Max responses::?1"];
 0x23 => x23_ReadMemoryByAddress, "ReadMemoryByAddress", ["Address:000000:3", "Size:01:1", "Transmission mode::?1", "Max responses::?1"];
 0x26 => x26_SetDataRates, "SetDataRates", ["Slow:FF:1", "Medium:FF:1", "Fast:FF:1"];
 0x27 => x27_SecurityAccess, "SecurityAccess", ["Access mode:01:1", "Key::?"];
 0x2C => x2C_DynamicallyDefineLocalIdentifier, "DynamicallyDefineLocalIdentifier", ["Dynamic ID:F0:1", "Definitions:04"];
 0x2E => x2E_WriteDataByCommonIdentifier, "WriteDataByCommonIdentifier", ["Common ID:6969:2", "Record:00"];
 0x2F => x2F_InputOutputControlByCommonIdentifier, "InputOutputControlByCommonIdentifier", ["Common ID:0001:2", "Options::?"];
 0x30 => x30_InputOutputControlByLocalIdentifier, "InputOutputControlByLocalIdentifier", ["Local ID:01:1", "Options::?"];
 0x31 => x31_StartRoutineByLocalIdentifier, "StartRoutineByLocalIdentifier", ["Routine ID:01:1", "Entry options::?"];
 0x32 => x32_StopRoutineByLocalIdentifier, "StopRoutineByLocalIdentifier", ["Routine ID:01:1", "Exit options::?"];
 0x33 => x33_RequestRoutineResultsByLocalIdentifier, "RequestRoutineResultsByLocalIdentifier", ["Routine ID:01:1"];
 0x34 => x34_RequestDownload, "RequestDownload", ["Parameters::?"];
 0x35 => x35_RequestUpload, "RequestUpload", ["Parameters::?"];
 0x36 => x36_TransferData, "TransferData", ["Parameters::?"];
 0x37 => x37_RequestTransferExit, "RequestTransferExit", ["Parameters::?"];
 0x38 => x38_StartRoutineByAddress, "StartRoutineByAddress", ["Address:000001:3", "Entry options::?"];
 0x39 => x39_StopRoutineByAddress, "StopRoutineByAddress", ["Address:000001:3", "Exit options::?"];
 0x3A => x3A_RequestRoutineResultsByAddress, "RequestRoutineResultsByAddress", ["Address:000001:3"];
 0x3B => x3B_WriteDataByLocalIdentifier, "WriteDataByLocalIdentifier", ["Local ID:01:1", "Record:00"];
 0x3D => x3D_WriteMemoryByAddress, "WriteMemoryByAddress", ["Address:000000:3", "Size:01:1", "Data:00"];
 0x3E => x3E_TesterPresent, "TesterPresent", ["Response required:01:?1"];
 0x80 => x80_EscapeCode, "EscapeCode", ["Manufacturer SID:01:1", "Record::?"];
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
