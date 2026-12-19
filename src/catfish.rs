//! Exact rules operate on complete messages, independent of framing and services.
use crate::{
    Result,
    channel::Message,
    config::{Kind, Layer, Workspace},
    protocol::{Fallback, ReplyPolicy, Wire},
    responder::{Decision, Responder},
    trace::Capture,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub transport: Kind,
    pub fallback: Fallback,
    pub rules: Vec<Rule>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    diagnostic: Option<Kind>,
    request: Wire,
    response: Wire,
    enabled: bool,
    delay_ms: u32,
    #[serde(default)]
    name: String,
}

struct Match {
    index: usize,
    enabled: bool,
    reply: Message,
    delay_ms: u32,
}
pub struct Rules {
    matches: HashMap<Message, Match>,
    fallback: ReplyPolicy,
}

impl Profile {
    pub fn compile(&mut self, target: &Layer) -> Result<Rules> {
        if self.transport != target.kind || !self.transport.transport() {
            return Err("Select a compatible transport".into());
        }
        let fallback = self.fallback.bind(target)?;
        let mut matches = HashMap::new();
        for (index, rule) in self.rules.iter_mut().enumerate() {
            let validate = || -> Result<_> {
                let request = target.kind.decode(&rule.request)?;
                let reply = target.kind.decode(&rule.response)?;
                let name = target.validate_pair(rule.diagnostic, &request, &reply)?;
                Ok((request, reply, name))
            };
            let (request, reply, name) =
                validate().map_err(|e| format!("Row {} · {e}", index + 1))?;
            rule.name = name;
            rule.request = Wire::from(&request);
            rule.response = Wire::from(&reply);
            if let Some(existing) = matches.insert(
                request,
                Match {
                    index,
                    enabled: rule.enabled,
                    reply,
                    delay_ms: rule.delay_ms,
                },
            ) {
                return Err(format!(
                    "Duplicate request in rows {} and {}",
                    existing.index + 1,
                    index + 1
                ));
            }
        }
        Ok(Rules { matches, fallback })
    }

    pub fn import(
        &mut self,
        target: &Layer,
        ws: &Workspace,
        capture: &Capture,
        id: &str,
        stack: bool,
    ) -> Result<(Rules, Report)> {
        let mut compiled = self.compile(target)?;
        let source = ws.get(id)?;
        let transport = if source.kind.diagnostic() {
            ws.get(&source.parent)?
        } else {
            source
        };
        if transport.kind != target.kind {
            return Err("Choose a log with the same transport".into());
        }
        let mut streams = vec![];
        if stack {
            streams.extend(ws.children(&transport.id).filter(|l| l.kind.diagnostic()));
        }
        streams.push(if stack { transport } else { source });
        let mut report = Report::default();
        for layer in streams {
            let diagnostic = layer.kind.diagnostic().then_some(layer.kind);
            report.skipped += capture.pairs(transport, layer, |request, response| {
                if let Some(existing) = compiled.matches.get(request) {
                    if existing.reply == *response {
                        report.duplicates += 1;
                    } else {
                        report.conflicts += 1;
                    }
                    return;
                }
                let Ok(name) = target.validate_pair(diagnostic, request, response) else {
                    report.incompatible += 1;
                    return;
                };
                compiled.matches.insert(
                    request.clone(),
                    Match {
                        index: self.rules.len(),
                        enabled: true,
                        reply: response.clone(),
                        delay_ms: 0,
                    },
                );
                self.rules.push(Rule {
                    diagnostic,
                    name,
                    request: request.into(),
                    response: response.into(),
                    enabled: true,
                    delay_ms: 0,
                });
                report.added += 1;
            });
        }
        Ok((compiled, report))
    }
}

#[derive(Default, Serialize)]
pub struct Report {
    added: usize,
    duplicates: usize,
    conflicts: usize,
    skipped: usize,
    incompatible: usize,
}

impl Rules {
    // Compilation uses table positions. A running session keeps stable numbers
    // for activity records and counters even as positions change.
    pub fn bind_ids(&mut self, ids: &[usize]) {
        for rule in self.matches.values_mut() {
            rule.index = ids[rule.index];
        }
    }
}

impl Responder for Rules {
    fn respond(&mut self, request: &Message) -> Decision {
        if let Some(rule) = self.matches.get(request).filter(|r| r.enabled) {
            return Decision {
                rule: Some(rule.index),
                reason: "Matched",
                reply: Some(rule.reply.clone()),
                delay_ms: rule.delay_ms,
            };
        }
        let reply = self.fallback.generate(request);
        let reason = if reply.is_some() {
            "Generated"
        } else if self.fallback.silent() {
            "No match"
        } else {
            "No default available"
        };
        Decision {
            rule: None,
            reason,
            reply,
            delay_ms: 0,
        }
    }
}
