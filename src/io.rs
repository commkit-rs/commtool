use crate::{
    Result,
    config::{Kind, Layer},
};
use commkit::ByteTransfer;
use commkit_hal_desktop::{InterfaceKind, UartDevice};
use commkit_link_can::{CanBusConfig, CanDataLink, CanError, CanFrame, TrackedCan};
use commkit_link_uart::{UartConfig, UartPacket};
use serde_json::{Value, json};

pub fn discover() -> Value {
    let info = commkit_hal_desktop::enumerate_interfaces();
    let mut devices = vec![];
    let mut errors = vec![];
    for item in info.interfaces {
        let kind = match item.kind() {
            InterfaceKind::Uart => "UART",
            InterfaceKind::Can { .. } => "CAN",
            _ => continue,
        };
        devices.push(json!({"id":item.id(),"type":kind,"label":item.to_string()}))
    }
    for e in info.errors {
        errors.push(format!("{}: {}", e.provider, e.source))
    }
    #[cfg(all(windows, target_pointer_width = "64"))]
    match commkit_hal_peak_can::enumerate() {
        Ok(list) => {
            for i in list {
                devices
                    .push(json!({"id":i.id(),"type":"CAN","label":i.to_string(),"fd":i.fd_capable}))
            }
        }
        Err(e) => errors.push(format!("PCAN: {e}")),
    }
    #[cfg(windows)]
    match commkit_hal_j2534::discover() {
        Ok(scan) => {
            for d in scan.devices {
                devices.push(json!({
                    "id":d.id(), "type":"CAN", "name":d.name(), "label":d.to_string(),
                    "fd":false, "listen_only":false, "available":d.available
                }));
            }
            errors.extend(scan.errors.into_iter().map(|e| format!("J2534: {e}")));
        }
        Err(e) => errors.push(format!("J2534: {e}")),
    }
    json!({"devices":devices,"errors":errors})
}
#[derive(Clone, Debug)]
pub enum Packet {
    Frame(CanFrame),
    Bytes(Vec<u8>),
}
impl Packet {
    pub fn data(&self) -> &[u8] {
        match self {
            Self::Frame(f) => f.data(),
            Self::Bytes(b) => b,
        }
    }
}
pub trait CanPort: TrackedCan + commkit_link_can::CanFilterBackend {}
impl<T: TrackedCan + commkit_link_can::CanFilterBackend> CanPort for T {}
#[derive(Debug)]
pub enum Fault {
    Can(&'static str, CanError),
    Other(String),
}
impl Fault {
    pub fn message(&self) -> String {
        match self {
            Self::Can(op, e) => format!("CAN {op}: {e:?}"),
            Self::Other(e) => e.clone(),
        }
    }
}
type IoResult<T> = std::result::Result<T, Fault>;

pub enum Port {
    Virtual,
    Can(Box<dyn CanPort>),
    Uart(Box<UartDevice<4128>>),
}
fn can_config(l: &Layer) -> CanBusConfig {
    CanBusConfig {
        baud_rate: l.rate,
        fd_enabled: l.fd,
        fd_baud_rate: l.fd.then_some(l.data_rate),
        listen_only: l.passive,
    }
}
impl Port {
    pub fn recover_can(&mut self, l: &Layer) -> Result<()> {
        let Self::Can(link) = self else {
            return Err("Expected CAN link".into());
        };
        if matches!(
            link.state(),
            commkit_link_can::CanBusState::Closed | commkit_link_can::CanBusState::BusOff
        ) {
            link.close().map_err(|e| format!("CAN reset: {e:?}"))?;
            link.open(&can_config(l))
                .map_err(|e| format!("CAN reopen: {e:?}"))?;
        }
        match link.state() {
            commkit_link_can::CanBusState::Closed | commkit_link_can::CanBusState::BusOff => {
                Err("CAN controller still offline".into())
            }
            _ => Ok(()),
        }
    }
    pub fn open(l: &Layer) -> Result<Self> {
        if l.device.starts_with("virtual-") {
            return Ok(Self::Virtual);
        }
        if l.kind == Kind::Uart {
            let port = l
                .device
                .strip_prefix("uart:")
                .ok_or("Invalid UART device")?;
            return UartDevice::open(port, UartConfig::new_8n1(l.rate))
                .map(|u| Self::Uart(Box::new(u)))
                .map_err(|e| e.to_string());
        }
        let cfg = can_config(l);
        #[cfg(windows)]
        if l.device.starts_with("j2534:") {
            let device =
                commkit_hal_j2534::CanDevice::from_id(&l.device).map_err(|e| e.to_string())?;
            let mut link = commkit_hal_j2534::CanLink::new(&device);
            link.open(&cfg).map_err(|e| {
                format!(
                    "J2534 open: {}",
                    link.load_error()
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("{e:?}"))
                )
            })?;
            return Ok(Self::Can(Box::new(link)));
        }
        #[cfg(all(windows, target_pointer_width = "32"))]
        if l.device.starts_with("peak-can:") {
            return Err("Use 64-bit Commtool for PCAN-Basic".into());
        }
        #[cfg(all(windows, target_pointer_width = "64"))]
        if l.device.starts_with("peak-can:") {
            let device = commkit_hal_peak_can::enumerate()
                .map_err(|e| e.to_string())?
                .into_iter()
                .find(|d| d.id() == l.device)
                .ok_or("PCAN device unavailable")?;
            let mut link = commkit_hal_peak_can::CanLink::new(&device);
            link.open(&cfg).map_err(|e| format!("PCAN open: {e:?}"))?;
            return Ok(Self::Can(Box::new(link)));
        }
        #[cfg(target_os = "linux")]
        if let Some(name) = l.device.strip_prefix("socketcan:") {
            let mut link = commkit_hal_desktop::socketcan::CanLink::from_name(name)
                .map_err(|e| e.to_string())?;
            link.open(&cfg)
                .map_err(|e| format!("SocketCAN open: {e:?}"))?;
            return Ok(Self::Can(Box::new(link)));
        }
        Err("Unsupported CAN provider on this OS".into())
    }
    pub fn send(&mut self, p: &Packet) -> IoResult<()> {
        match (self, p) {
            (Self::Virtual, _) => Ok(()),
            (Self::Can(c), Packet::Frame(f)) => {
                c.send_tracked(f).map_err(|e| Fault::Can("send", e))
            }
            (Self::Uart(u), Packet::Bytes(b)) => u
                .send_packet(
                    &UartPacket::new(b).map_err(|_| Fault::Other("UART packet too long".into()))?,
                )
                .map_err(|e| Fault::Other(e.to_string())),
            _ => Err(Fault::Other("Wrong link type".into())),
        }
    }
    pub fn done(&mut self) -> IoResult<bool> {
        match self {
            Self::Virtual => Ok(true),
            Self::Can(c) => c.poll_tx().map_err(|e| Fault::Can("confirmation", e)),
            Self::Uart(u) => u.poll_tx().map_err(|e| Fault::Other(e.to_string())),
        }
    }
    pub fn recv(&mut self) -> IoResult<Option<Packet>> {
        match self {
            Self::Virtual => Ok(None),
            Self::Can(c) => c
                .recv()
                .map(|p| p.map(Packet::Frame))
                .map_err(|e| Fault::Can("receive", e)),
            Self::Uart(u) => u
                .receive_packet()
                .map(|p| p.map(|b| Packet::Bytes(b.as_bytes().to_vec())))
                .map_err(|e| Fault::Other(e.to_string())),
        }
    }
}
impl Drop for Port {
    fn drop(&mut self) {
        if let Self::Can(c) = self {
            let _ = c.close();
        }
    }
}
