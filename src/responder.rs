//! Complete-message server. Framing, flow control and transmit confirmation stay in Channel.
use crate::channel::Message;
use std::collections::VecDeque;

pub trait Responder: Send {
    fn respond(&mut self, request: &Message) -> Decision;
}

pub struct Decision {
    pub rule: Option<usize>,
    pub reason: &'static str,
    pub reply: Option<Message>,
    pub delay_ms: u32,
}

struct Scheduled {
    due: u64,
    message: Message,
    global: bool,
}

pub struct Server {
    handler: Box<dyn Responder>,
    queue: VecDeque<Scheduled>,
    seq: u64,
    events: VecDeque<serde_json::Value>,
    hits: std::collections::HashMap<usize, u64>,
}

impl Server {
    #[cfg(feature = "desktop")]
    pub fn new(handler: Box<dyn Responder>) -> Self {
        Self {
            handler,
            queue: Default::default(),
            seq: 0,
            events: Default::default(),
            hits: Default::default(),
        }
    }

    // Pending messages already own their replies. Only future requests use the new handler.
    #[cfg(feature = "desktop")]
    pub fn replace_handler(&mut self, handler: Box<dyn Responder>) -> Box<dyn Responder> {
        std::mem::replace(&mut self.handler, handler)
    }

    fn record(
        &mut self,
        at: u64,
        direction: &str,
        message: &Message,
        note: &str,
        rule: Option<usize>,
    ) {
        self.seq += 1;
        if self.events.len() == 256 {
            self.events.pop_front();
        }
        self.events.push_back(serde_json::json!({
            "seq":self.seq, "at":at, "dir":direction, "message":message.display_text(), "note":note,"rule":rule
        }));
    }

    pub fn receive(&mut self, now: u64, message: &Message, global: bool) {
        let mut decision = self.handler.respond(message);
        if global
            && decision
                .reply
                .as_ref()
                .is_some_and(|r| !r.broadcast_reply_allowed())
        {
            decision.reason = "Suppressed global acknowledgement";
            decision.reply = None;
        }
        if let Some(i) = decision.rule {
            *self.hits.entry(i).or_default() += 1;
        }
        self.record(now, "RX", message, decision.reason, decision.rule);
        if let Some(reply) = decision.reply {
            if self.queue.len() >= 64 {
                self.failed(now, "Reply queue full");
                return;
            }
            let due = now + u64::from(decision.delay_ms) * 1000;
            // Equal deadlines keep receive order. Delayed replies don't stall later requests.
            let index = self.queue.partition_point(|r| r.due <= due);
            self.queue.insert(
                index,
                Scheduled {
                    due,
                    message: reply,
                    global,
                },
            );
        }
    }
    pub fn next(&mut self, now: u64) -> Option<(Message, bool)> {
        self.queue
            .pop_front_if(|r| r.due <= now)
            .map(|r| (r.message, r.global))
    }
    pub fn sent(&mut self, now: u64, message: &Message) {
        self.record(now, "TX", message, "Sent", None);
    }
    pub fn failed(&mut self, now: u64, reason: &str) {
        self.record(now, "ERR", &Message::EMPTY, reason, None);
    }
    #[cfg(feature = "desktop")]
    pub fn status(&self, after: u64) -> serde_json::Value {
        serde_json::json!({"events":self.events.iter().filter(|e|e["seq"].as_u64().unwrap()>after).collect::<Vec<_>>(),
            "hits":self.hits, "queued":self.queue.len()})
    }
}
