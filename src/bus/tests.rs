use super::*;
use crate::diag::Exchange;
use commkit::DataLink;
use commkit_link_can::{
    CanBusConfig, CanDataLink, CanErrorCounters, CanFilter, CanFilterBackend, CanFilterError,
    TrackedCan,
};
use std::{cell::RefCell, rc::Rc};

#[derive(Default)]
struct Driver {
    state: Option<CanBusState>,
    send: VecDeque<ResultCode<()>>,
    confirmation: VecDeque<ResultCode<bool>>,
    rx: VecDeque<ResultCode<CanFrame>>,
    writes: usize,
    opens: usize,
    fail_open: bool,
    fail_commit: bool,
    commits: usize,
    filters: Vec<CanFilter>,
    aborts: usize,
}
type ResultCode<T> = std::result::Result<T, CanError>;
struct Link(Rc<RefCell<Driver>>);
impl DataLink for Link {
    type Packet = CanFrame;
    type PhysicalConfig = CanBusConfig;
    type Error = CanError;
    fn send(&mut self, _: &CanFrame) -> ResultCode<()> {
        let mut d = self.0.borrow_mut();
        d.send.pop_front().unwrap_or(Ok(()))?;
        d.writes += 1;
        Ok(())
    }
    fn recv(&mut self) -> ResultCode<Option<CanFrame>> {
        self.0.borrow_mut().rx.pop_front().transpose()
    }
}
impl CanDataLink for Link {
    fn open(&mut self, _: &CanBusConfig) -> ResultCode<()> {
        let mut d = self.0.borrow_mut();
        d.opens += 1;
        if d.fail_open {
            return Err(CanError::NotOpen);
        }
        d.state = Some(CanBusState::ErrorActive);
        Ok(())
    }
    fn close(&mut self) -> ResultCode<()> {
        self.0.borrow_mut().state = Some(CanBusState::Closed);
        Ok(())
    }
    fn state(&self) -> CanBusState {
        self.0.borrow().state.unwrap_or(CanBusState::ErrorActive)
    }
    fn error_counters(&self) -> CanErrorCounters {
        CanErrorCounters::default()
    }
}
impl TrackedCan for Link {
    fn send_tracked(&mut self, frame: &CanFrame) -> ResultCode<()> {
        self.send(frame)
    }
    fn poll_tx(&mut self) -> ResultCode<bool> {
        self.0
            .borrow_mut()
            .confirmation
            .pop_front()
            .unwrap_or(Ok(true))
    }
    fn abort_tracked(&mut self) {
        self.0.borrow_mut().aborts += 1;
    }
}
impl CanFilterBackend for Link {
    fn begin(&mut self) {
        self.0.borrow_mut().filters.clear();
    }
    fn add(&mut self, filter: CanFilter) -> std::result::Result<(), CanFilterError> {
        self.0.borrow_mut().filters.push(filter);
        Ok(())
    }
    fn commit(&mut self) -> std::result::Result<(), CanFilterError> {
        if self.0.borrow().fail_commit {
            return Err(CanFilterError::BackendFailure);
        }
        self.0.borrow_mut().commits += 1;
        Ok(())
    }
    fn abort(&mut self) {}
}

fn bench() -> (Bus, Rc<RefCell<Driver>>, Trace) {
    let mut ws = Workspace::demo();
    ws.nodes[0].device = "peak-can:test".into();
    ws.nodes[0].fd = true;
    let mut bus = Bus::new(&ws.nodes[0], &ws).unwrap();
    let driver = Rc::new(RefCell::new(Driver::default()));
    bus.port = Some(Port::Can(Box::new(Link(driver.clone()))));
    (bus, driver, Trace::new())
}
fn request(bus: &mut Bus) {
    let pdu = vec![0x3e, 0];
    let exchange = Exchange::new(crate::config::Kind::Uds, 12, pdu.clone(), false, false).unwrap();
    bus.channels[0].start(pdu, Some(exchange)).unwrap();
}
#[test]
fn busy_then_pending_allows_rx_and_preserves_reply() {
    let (mut bus, d, mut trace) = bench();
    d.borrow_mut().send.push_back(Err(CanError::TxBusy));
    d.borrow_mut().confirmation.push_back(Ok(false));
    request(&mut bus);
    bus.poll(&mut trace, &mut 0).unwrap();
    bus.poll(&mut trace, &mut 0).unwrap();
    assert_eq!(d.borrow().writes, 1);
    d.borrow_mut().rx.extend([
        CanFrame::new(can_id("456").unwrap(), true, true, false, &[0; 12]),
        CanFrame::new(
            can_id("18DAF910").unwrap(),
            false,
            false,
            false,
            &[2, 0x7e, 0],
        ),
    ]);
    bus.poll(&mut trace, &mut 0).unwrap();
    assert_eq!(trace.inspect(1)["event"]["can"], "456");
    assert!(bus.busy());
    bus.poll(&mut trace, &mut 0).unwrap();
    assert_eq!(
        bus.channels[0].results.back().unwrap()["status"],
        "positive"
    );
    assert_eq!(d.borrow().writes, 1);
    assert!(!bus.busy());
}
#[test]
fn transport_send_keeps_its_turn_after_tester_present_stops() {
    let (mut bus, driver, mut trace) = bench();
    bus.channels[0].timer = Some(0);
    bus.poll(&mut trace, &mut 0).unwrap();
    bus.poll(&mut trace, &mut 0).unwrap();
    let ch = &mut bus.channels[0];
    assert!(ch.start(vec![0; 4096], None).is_err());
    ch.start(vec![0x10, 0x01], None).unwrap();
    let (receipt, confirmed) = std::sync::mpsc::channel();
    ch.tx_receipt = Some(receipt);
    ch.timer = None;
    driver.borrow_mut().rx.push_back(CanFrame::new(
        can_id("18DAF910").unwrap(),
        false,
        false,
        false,
        &[2, 0x7e, 0],
    ));
    bus.poll(&mut trace, &mut 0).unwrap();
    assert_eq!(driver.borrow().writes, 1);
    assert!(bus.busy());
    assert!(confirmed.try_recv().is_err());
    assert!(bus.channels[0].start(vec![0x10, 0x02], None).is_err());
    bus.poll(&mut trace, &mut 0).unwrap();
    bus.poll(&mut trace, &mut 0).unwrap();
    assert_eq!(driver.borrow().writes, 2);
    let seq = confirmed.try_recv().unwrap().unwrap();
    assert_eq!(trace.inspect(seq)["event"]["data"], "10 01");
    assert_eq!(trace.inspect(trace.seq())["event"]["data"], "10 01");
    assert!(!bus.busy());
}
#[test]
fn transient_faults_do_not_close_or_replay() {
    let (mut bus, d, mut trace) = bench();
    d.borrow_mut().rx.push_back(Err(CanError::Overrun));
    bus.poll(&mut trace, &mut 0).unwrap();
    assert_eq!(trace.inspect(1)["event"]["dir"], "ERR");
    d.borrow_mut()
        .confirmation
        .push_back(Err(CanError::TransmitFailed));
    request(&mut bus);
    for _ in 0..4 {
        bus.poll(&mut trace, &mut 0).unwrap();
    }
    assert_eq!(d.borrow().writes, 1);
    assert_eq!(
        bus.channels[0].results.back().unwrap()["status"],
        "transport_error"
    );
    assert!(!bus.busy());
    assert!(bus.online() && !bus.recovering());
    request(&mut bus);
    bus.poll(&mut trace, &mut 0).unwrap();
    bus.flight.as_mut().unwrap().deadline = 0;
    bus.poll(&mut trace, &mut 0).unwrap();
    assert!(!bus.busy());
    assert_eq!(d.borrow().aborts, 2);
    request(&mut bus);
    bus.poll(&mut trace, &mut 0).unwrap();
    bus.poll(&mut trace, &mut 0).unwrap();
    assert_eq!(d.borrow().writes, 3);
    assert_eq!(d.borrow().opens, 0);
    assert_eq!(trace.inspect(trace.seq())["event"]["dir"], "TX");
}
#[test]
fn monitor_opens_both_formats_through_recovery_and_only_counts_confirmed_tx() {
    let (mut bus, driver, mut trace) = bench();
    let mut ws = Workspace::demo();
    ws.nodes[0].filters = Some(vec![]);
    bus.filters = Some(Bank::new(&ws.nodes[0], &ws).unwrap());
    let all = [CanFilter::all_standard(), CanFilter::all_extended()];
    bus.set_monitor(true, None).unwrap();
    assert_eq!(driver.borrow().filters, all);
    driver
        .borrow_mut()
        .confirmation
        .push_back(Err(CanError::TransmitFailed));
    let packet = bus.raw_packet("123", vec![1]).unwrap();
    bus.queue(packet, None).unwrap();
    for _ in 0..3 {
        bus.poll(&mut trace, &mut 0).unwrap();
    }
    let page = bus
        .monitor
        .as_mut()
        .unwrap()
        .update(&json!({}), trace.timestamp_us())
        .unwrap();
    assert_eq!(page["total"], 0);
    driver.borrow_mut().filters.clear();
    bus.retry_at = Some(0);
    bus.poll(&mut trace, &mut 0).unwrap();
    assert_eq!(driver.borrow().filters, all);
    bus.set_monitor(false, None).unwrap();
    assert_eq!(driver.borrow().filters.len(), 3);
    assert!(driver.borrow().filters.iter().all(|f| f.mask != 0));
}
#[test]
fn bus_off_reopens_and_restores_filters_without_replaying() {
    let (mut bus, d, mut trace) = bench();
    bus.channels[0].timer = Some(0);
    bus.poll(&mut trace, &mut 0).unwrap();
    assert_eq!(d.borrow().writes, 1);
    request(&mut bus);
    assert!(bus.channels[0].waiting(12));
    d.borrow_mut().state = Some(CanBusState::BusOff);
    d.borrow_mut().confirmation.push_back(Err(CanError::BusOff));
    bus.poll(&mut trace, &mut 0).unwrap();
    assert!(bus.recovering());
    assert!(bus.channels[0].timer.is_none());
    assert!(!bus.busy());
    let queued = bus.channels[0].results.back().unwrap();
    assert_eq!(queued["request"], 12);
    assert_eq!(queued["status"], "transport_error");
    d.borrow_mut().fail_open = true;
    bus.retry_at = Some(0);
    bus.poll(&mut trace, &mut 0).unwrap();
    assert!(bus.recovering());
    assert_eq!(d.borrow().commits, 0);
    assert_eq!(d.borrow().opens, 1);
    bus.poll(&mut trace, &mut 0).unwrap();
    assert_eq!(d.borrow().opens, 1);
    d.borrow_mut().fail_open = false;
    bus.retry_at = Some(0);
    bus.poll(&mut trace, &mut 0).unwrap();
    assert!(bus.online() && !bus.recovering());
    assert_eq!(d.borrow().opens, 2);
    assert_eq!(d.borrow().commits, 1);
    assert_eq!(trace.inspect(trace.seq())["event"]["note"], "CAN recovered");
    bus.poll(&mut trace, &mut 0).unwrap();
    assert_eq!(d.borrow().writes, 1);
    request(&mut bus);
    bus.poll(&mut trace, &mut 0).unwrap();
    assert_eq!(d.borrow().writes, 2);
}

#[test]
fn live_filter_commit_preserves_request_and_rolls_back_on_failure() {
    let (mut bus, driver, mut trace) = bench();
    let ws = Workspace::demo();
    let mut root = bus.cfg.clone();
    root.filters = Some(vec![]);
    request(&mut bus);
    driver.borrow_mut().fail_commit = true;
    assert!(bus.configure_filters(&root, &ws).is_err());
    assert!(bus.cfg.filters.is_none());
    assert!(bus.busy());
    driver.borrow_mut().fail_commit = false;
    bus.configure_filters(&root, &ws).unwrap();
    assert_eq!(driver.borrow().filters.len(), 3);
    assert!(bus.busy());
    assert_eq!(driver.borrow().opens, 0);
    bus.set_monitor(true, Some(1)).unwrap();
    driver.borrow_mut().fail_commit = true;
    bus.release_monitor(1, &mut trace);
    assert!(bus.recovering());
    assert!(!bus.monitoring());
    driver.borrow_mut().fail_commit = false;
    bus.retry_at = Some(0);
    bus.poll(&mut trace, &mut 0).unwrap();
    assert_eq!(driver.borrow().filters.len(), 3);
}
