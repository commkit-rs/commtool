//! LINKTYPE_CAN_SOCKETCAN (227). The ID uses network byte order independently
//! of the capture file's own byte order.
use super::*;
use pcap_file::{
    DataLink::CAN_SOCKETCAN,
    pcap::{PcapHeader, PcapPacket, PcapReader, PcapWriter},
    pcapng::{
        Block, PcapNgReader, PcapNgWriter,
        blocks::{
            enhanced_packet::{EnhancedPacketBlock, EnhancedPacketOption},
            interface_description::InterfaceDescriptionBlock,
        },
    },
};
use std::time::Duration;

pub enum Wireshark {
    Pcap,
    PcapNg,
}
const EFF: u32 = 1 << 31;
const RTR: u32 = 1 << 30;
const ERR: u32 = 1 << 29;
const BRS: u8 = 1;
const FDF: u8 = 4;

fn decode(out: &mut Import, time: Duration, bus: u32, tx: bool, data: &[u8]) -> Result<()> {
    if data.len() < 8 {
        return Err("Truncated SocketCAN header".into());
    }
    let raw = u32::from_be_bytes(data[..4].try_into().unwrap());
    if raw & ERR != 0 {
        out.skipped += 1;
        return Ok(());
    }
    let id = if raw & EFF != 0 {
        CanId::Extended(raw & 0x1fff_ffff)
    } else {
        CanId::Standard((raw & 0x7ff) as u16)
    };
    let len = data[4] as usize;
    let fd = data.len() > 16 || len > 8 || data[5] & FDF != 0;
    let rtr = raw & RTR != 0;
    if len > 64 || rtr && len > 8 {
        return Err("Invalid SocketCAN length".into());
    }
    let bytes = if rtr {
        &[0u8; 8][..len]
    } else {
        data.get(8..8 + len).ok_or("Truncated SocketCAN data")?
    };
    let frame = CanFrame::new(id, fd, fd && data[5] & BRS != 0, rtr, bytes)
        .map_err(|e| format!("Invalid SocketCAN frame: {e:?}"))?;
    out.add(Frame {
        time: time.as_micros().try_into().map_err(err)?,
        bus,
        dir: if tx { "TX" } else { "RX" },
        frame,
    })
}

fn encode(row: &Event) -> Result<Vec<u8>> {
    let frame = to_frame(row)?;
    let mut raw = frame.id.raw();
    if frame.id.is_extended() {
        raw |= EFF
    }
    if frame.rtr {
        raw |= RTR
    }
    let mut wire = vec![0; if frame.fd { 72 } else { 16 }];
    wire[..4].copy_from_slice(&raw.to_be_bytes());
    wire[4] = frame.data().len() as u8;
    if frame.fd {
        wire[5] = FDF | u8::from(frame.brs)
    }
    if !frame.rtr {
        wire[8..8 + frame.data().len()].copy_from_slice(frame.data());
    }
    Ok(wire)
}

impl ImportExportProvider for Wireshark {
    fn name(&self) -> &'static str {
        match self {
            Self::Pcap => "Wireshark PCAP",
            Self::PcapNg => "Wireshark PCAPNG",
        }
    }
    fn supported_extensions(&self) -> &'static [&'static str] {
        match self {
            Self::Pcap => &["pcap"],
            Self::PcapNg => &["pcapng"],
        }
    }
    fn supported_types(&self) -> &'static [DataType] {
        &[DataType::CanFrame]
    }
    fn try_from_file(&self, input: &mut dyn BufRead, limits: BufferLimits) -> Result<Import> {
        let mut out = Import::new(limits);
        match self {
            Self::Pcap => {
                let mut reader = PcapReader::new(input).map_err(err)?;
                if reader.header().datalink != CAN_SOCKETCAN {
                    return Err("Expected a SocketCAN capture (link type 227)".into());
                }
                while let Some(packet) = reader.next_packet() {
                    let p = packet.map_err(err)?;
                    decode(&mut out, p.timestamp(), 0, false, p.data())?;
                }
            }
            Self::PcapNg => {
                let mut reader = PcapNgReader::new(input).map_err(err)?;
                let mut base = 0u32;
                let mut next = 0;
                while let Some(block) = reader.next_block() {
                    let (block, state) = block.map_err(err)?;
                    match block {
                        Block::SectionHeader(_) => base = next,
                        Block::InterfaceDescription(_) => next += 1,
                        Block::EnhancedPacket(p) => {
                            let iface = state
                                .interfaces()
                                .get(p.interface_id as usize)
                                .ok_or("Missing PCAPNG interface")?;
                            if iface.linktype != CAN_SOCKETCAN {
                                out.skipped += 1;
                                continue;
                            }
                            let tx = p
                                .options
                                .iter()
                                .any(|o| matches!(o, EnhancedPacketOption::Flags(v) if v&3==2));
                            decode(&mut out, p.timestamp, base + p.interface_id, tx, &p.data)?;
                        }
                        Block::Packet(_) | Block::SimplePacket(_) => out.skipped += 1,
                        _ => (),
                    }
                }
            }
        }
        out.finish()?;
        Ok(out)
    }
    fn try_to_file(&self, output: &mut dyn Write, source: &Export<'_>) -> Result<(usize, usize)> {
        let first = source.rows.first().ok_or("No CAN frames")?;
        match self {
            Self::Pcap => {
                let header = PcapHeader {
                    datalink: CAN_SOCKETCAN,
                    snaplen: 72,
                    ..Default::default()
                };
                let mut w = PcapWriter::with_header(output, header).map_err(err)?;
                for row in &source.rows {
                    if row.id != first.id {
                        return Err(
                            "PCAP supports one bus. Choose PCAPNG to preserve multiple buses."
                                .into(),
                        );
                    }
                    let wire = encode(row)?;
                    let packet =
                        PcapPacket::new(Duration::from_micros(row.time), wire.len() as u32, wire)
                            .map_err(err)?;
                    w.write_packet(&packet).map_err(err)?;
                }
            }
            Self::PcapNg => {
                let mut w = PcapNgWriter::new(output).map_err(err)?;
                let mut buses = HashMap::new();
                for row in &source.rows {
                    let next = buses.len() as u32;
                    let bus = *buses.entry(&row.id).or_insert(next);
                    if bus == next {
                        w.write_pcapng_block(InterfaceDescriptionBlock::new(CAN_SOCKETCAN, 72))
                            .map_err(err)?;
                    }
                    let wire = encode(row)?;
                    w.write_pcapng_block(EnhancedPacketBlock {
                        interface_id: bus,
                        timestamp: Duration::from_micros(row.time),
                        original_len: wire.len() as u32,
                        data: wire.into(),
                        options: vec![EnhancedPacketOption::Flags(if row.dir == "TX" {
                            2
                        } else {
                            1
                        })],
                    })
                    .map_err(err)?;
                }
            }
        }
        Ok((source.rows.len(), 0))
    }
}
