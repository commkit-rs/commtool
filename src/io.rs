use crate::{
    Result,
    config::{Kind, Layer},
};
use commkit::ByteTransfer;
use commkit_hal_desktop::{
    DeviceDescriptor, DeviceManager, InterfaceDescriptor, InterfaceKind, InterfaceLease, UartDevice,
};
#[cfg(any(windows, target_os = "linux"))]
use commkit_link_can::CanDataLink;
use commkit_link_can::{CanBusConfig, CanError, CanFrame, TrackedCan};
use commkit_link_uart::{TrackedUart, UartConfig, UartError, UartPacket};
use serde_json::{Value, json};

fn describe(device: &DeviceDescriptor) -> Value {
    let interfaces = device
        .interfaces
        .iter()
        .filter_map(|i| {
            let (kind, fd) = match i.kind {
                InterfaceKind::Can { fd_capable } => ("CAN", fd_capable),
                InterfaceKind::Uart => ("UART", false),
                _ => return None,
            };
            Some(json!({
                "key":i.key,"name":i.name,"type":kind,"fd":fd,
                "listen_only":i.listen_only,"optional":i.optional
            }))
        })
        .collect::<Vec<_>>();
    json!({"id":device.id,"label":device.name,"interfaces":interfaces})
}

pub fn discover(grouped: bool) -> Value {
    let info = commkit_hal_desktop::enumerate_interfaces();
    let mut devices = vec![];
    let mut errors = vec![];
    for item in info.interfaces {
        if grouped {
            devices.push(describe(&DeviceDescriptor::from(&item)));
        } else {
            let kind = match item.kind() {
                InterfaceKind::Uart => "UART",
                InterfaceKind::Can { .. } => "CAN",
                _ => continue,
            };
            devices.push(json!({"id":item.id(),"type":kind,"label":item.to_string()}));
        }
    }
    for e in info.errors {
        errors.push(format!("{}: {}", e.provider, e.source))
    }
    #[cfg(all(windows, target_pointer_width = "64"))]
    match commkit_hal_peak_can::devices() {
        Ok(list) => {
            for d in list {
                let mut descriptor = describe(&d.descriptor);
                for (index, c) in d.channels().iter().enumerate() {
                    descriptor["interfaces"][index]["legacy_id"] = json!(c.id());
                    if !grouped {
                        devices.push(json!({"id":c.id(),"type":"CAN","label":c.to_string(),"fd":c.fd_capable}));
                    }
                }
                if grouped {
                    devices.push(descriptor);
                }
            }
        }
        Err(e) => errors.push(format!("PCAN: {e}")),
    }
    #[cfg(windows)]
    match commkit_hal_j2534::discover() {
        Ok(scan) => {
            for d in scan.devices {
                if grouped {
                    let mut device = describe(&d.descriptor());
                    device["available"] = json!(d.available);
                    devices.push(device);
                } else {
                    devices.push(json!({
                        "id":d.id(), "type":"CAN", "name":d.name(), "label":d.to_string(),
                        "fd":false, "listen_only":false, "available":d.available
                    }));
                }
            }
            errors.extend(scan.errors.into_iter().map(|e| format!("J2534: {e}")));
        }
        Err(e) => errors.push(format!("J2534: {e}")),
    }
    if grouped {
        let mut interfaces = (0..3)
            .map(|n| {
                InterfaceDescriptor::new(
                    format!("can{n}"),
                    format!("CAN{n}"),
                    InterfaceKind::Can { fd_capable: true },
                )
            })
            .collect::<Vec<_>>();
        interfaces.push(InterfaceDescriptor::new(
            "uart",
            "UART",
            InterfaceKind::Uart,
        ));
        devices.push(describe(&DeviceDescriptor {
            id: "virtual-board:1".into(),
            name: "Virtual module 1".into(),
            interfaces,
        }));
    }
    json!({"devices":devices,"errors":errors})
}

pub enum Device {
    Independent,
    #[cfg(windows)]
    J2534(commkit_hal_j2534::Device),
}
pub type Devices = DeviceManager<Device>;
pub type Lease = InterfaceLease<Device>;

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
pub const UART_CAPACITY: usize = 4128;
const _: () = assert!(commkit_tp_cobs::max_encoded_len(4095).unwrap() < UART_CAPACITY);

pub trait UartPort: TrackedUart<Packet = UartPacket<UART_CAPACITY>> {
    fn fault(&mut self, error: UartError) -> Fault {
        Fault::Other(format!("UART: {error:?}"))
    }
}
impl UartPort for UartDevice<UART_CAPACITY> {
    fn fault(&mut self, error: UartError) -> Fault {
        Fault::Other(
            self.take_io_error()
                .map(|e| e.to_string())
                .unwrap_or_else(|| format!("UART: {error:?}")),
        )
    }
}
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
    #[cfg_attr(target_os = "macos", allow(dead_code))] // No native CAN adapter yet.
    Can(Box<dyn CanPort>),
    Uart(Box<dyn UartPort>),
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
    pub fn open(l: &Layer, devices: &mut Devices, extended: bool) -> Result<(Self, Lease)> {
        #[cfg(all(windows, target_pointer_width = "64"))]
        if l.device.starts_with("peak-can:") {
            for board in commkit_hal_peak_can::devices().map_err(|e| e.to_string())? {
                if let Some((key, c)) = board.resolve(&l.device, &l.interface) {
                    let lease = devices
                        .acquire(&board.descriptor.id, key, || Ok(Device::Independent))
                        .map_err(|e| e.to_string())?;
                    let mut link = commkit_hal_peak_can::CanLink::new(c);
                    link.open(&can_config(l))
                        .map_err(|e| format!("PCAN open: {e:?}"))?;
                    return Ok((Self::Can(Box::new(link)), lease));
                }
            }
            return Err("PCAN device unavailable".into());
        }
        #[cfg(not(windows))]
        let _ = extended;
        let lease = devices
            .acquire(&l.device, &l.interface, || {
                #[cfg(windows)]
                if l.device.starts_with("j2534:") {
                    let d = commkit_hal_j2534::CanDevice::from_id(&l.device)?;
                    return Ok(Device::J2534(commkit_hal_j2534::Device::new(&d, extended)));
                }
                Ok(Device::Independent)
            })
            .map_err(|e| e.to_string())?;
        let port = Self::open_channel(l, &lease)?;
        Ok((port, lease))
    }
    fn open_channel(l: &Layer, _lease: &Lease) -> Result<Self> {
        if l.device.starts_with("virtual-") {
            return Ok(Self::Virtual);
        }
        if l.kind == Kind::Uart {
            let port = l
                .device
                .strip_prefix("uart:")
                .ok_or("Invalid UART device")?;
            return UartDevice::<UART_CAPACITY>::open(port, UartConfig::new_8n1(l.rate))
                .map(|u| Self::Uart(Box::new(u)))
                .map_err(|e| e.to_string());
        }
        #[cfg(windows)]
        if let Device::J2534(device) = _lease.device() {
            let channel = commkit_hal_j2534::CanChannel::from_key(_lease.key())
                .ok_or("Invalid J2534 channel")?;
            let mut link = device.can_link(channel);
            link.open(&can_config(l)).map_err(|e| {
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
        #[cfg(target_os = "linux")]
        if let Some(name) = l.device.strip_prefix("socketcan:") {
            let mut link = commkit_hal_desktop::socketcan::CanLink::from_name(name)
                .map_err(|e| e.to_string())?;
            link.open(&can_config(l))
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
                .send(&UartPacket::new(b).map_err(|_| Fault::Other("UART packet too long".into()))?)
                .map_err(|e| u.fault(e)),
            _ => Err(Fault::Other("Wrong link type".into())),
        }
    }
    pub fn done(&mut self) -> IoResult<bool> {
        match self {
            Self::Virtual => Ok(true),
            Self::Can(c) => c.poll_tx().map_err(|e| Fault::Can("confirmation", e)),
            Self::Uart(u) => u.poll_tx().map_err(|e| u.fault(e)),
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
                .recv()
                .map(|p| p.map(|b| Packet::Bytes(b.as_bytes().to_vec())))
                .map_err(|e| u.fault(e)),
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
