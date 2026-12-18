//! Keep a copy of the exact filters emitted by commkit's reduction pass.
use crate::{
    Result,
    config::{Layer, Workspace, can_id, id_text},
    io::Port,
};
use commkit_link_can::{
    CanFilter as Filter, CanFilterBackend, CanFilterError, CanFilterHandle, CanFilterManager,
    CanFilterStore, CanFrame,
};
use serde_json::{Value, json};
const STORES: usize = 65;
const ENTRIES: usize = 16;
#[derive(Default)]
struct Backend {
    active: Vec<Filter>,
    staged: Vec<Filter>,
}
impl CanFilterBackend for Backend {
    fn begin(&mut self) {
        self.staged.clear()
    }
    fn add(&mut self, f: Filter) -> std::result::Result<(), CanFilterError> {
        self.staged.push(f);
        Ok(())
    }
    fn commit(&mut self) -> std::result::Result<(), CanFilterError> {
        std::mem::swap(&mut self.active, &mut self.staged);
        Ok(())
    }
    fn abort(&mut self) {
        self.staged.clear()
    }
}
pub struct Bank {
    manager: Box<CanFilterManager<Backend, STORES, ENTRIES>>,
    owners: Vec<(String, CanFilterHandle)>,
}
fn describe(f: &Filter) -> Value {
    json!({"id":id_text(f.id),"mask":format!("{:0width$X}",f.mask,width=if f.id.is_extended(){8}else{3}),"format":if f.id.is_extended(){"29-bit"}else{"11-bit"}})
}
impl Bank {
    pub fn new(root: &Layer, ws: &Workspace) -> Result<Self> {
        let mut bank = Self {
            manager: Box::new(CanFilterManager::new(Backend::default())),
            owners: vec![],
        };
        let raw = match &root.filters {
            None => vec![Filter::all_standard(), Filter::all_extended()],
            Some(list) => list
                .iter()
                .map(|f| {
                    let id = can_id(&f.id)?;
                    let mask = u32::from_str_radix(crate::config::hex_digits(&f.mask), 16)
                        .map_err(|_| "Invalid hex mask")?;
                    Ok(Filter::masked(id, mask))
                })
                .collect::<Result<Vec<_>>>()?,
        };
        bank.register(&root.id, raw)?;
        for n in ws.children(&root.id) {
            if n.kind == crate::config::Kind::J1939Tp {
                let (local, peer) = crate::j1939::addresses(n)?;
                let mut filters = Vec::new();
                for addr in [Some(peer), (root.passive || n.passive).then_some(local)]
                    .into_iter()
                    .flatten()
                {
                    filters.push(Filter::masked(
                        commkit_link_can::CanId::Extended(addr.into()),
                        0xff,
                    ));
                    if n.fd {
                        filters.push(Filter::exact(commkit_link_can::CanId::Standard(
                            addr.into(),
                        )))
                    }
                }
                bank.register(&n.id, filters)?;
                continue;
            }
            let mut filters = vec![Filter::exact(can_id(&n.rx)?)];
            if root.passive || n.passive {
                filters.push(Filter::exact(can_id(&n.tx)?))
            }
            bank.register(&n.id, filters)?;
        }
        bank.manager
            .update()
            .map_err(|e| format!("Filter update: {e:?}"))?;
        Ok(bank)
    }
    fn register(&mut self, id: &str, filters: Vec<Filter>) -> Result<()> {
        let mut store = CanFilterStore::new();
        for f in filters {
            store.add(f).map_err(|e| format!("{id} filter: {e:?}"))?
        }
        let h = self
            .manager
            .register(store)
            .map_err(|e| format!("{id}: {e:?}"))?;
        self.owners.push((id.into(), h));
        Ok(())
    }
    fn effective(&self, monitoring: bool) -> &[Filter] {
        const OPEN: [Filter; 2] = [Filter::all_standard(), Filter::all_extended()];
        if monitoring {
            &OPEN
        } else {
            &self.manager.backend().active
        }
    }
    pub fn install(&self, port: &mut Port, monitoring: bool) -> Result<()> {
        if let Port::Can(link) = port {
            link.begin();
            let result = self
                .effective(monitoring)
                .iter()
                .try_for_each(|f| link.add(*f))
                .and_then(|()| link.commit());
            if let Err(e) = result {
                link.abort();
                return Err(format!("Filter commit failed: {e:?}"));
            }
        }
        Ok(())
    }
    pub fn accepts(&self, f: &CanFrame) -> bool {
        !f.rtr
            && self
                .manager
                .backend()
                .active
                .iter()
                .any(|filter| filter.matches(f.id))
    }
    pub fn recipients<'a>(&'a self, f: &'a CanFrame) -> impl Iterator<Item = bool> + 'a {
        // Registration order follows the channel vector. Slot 0 is the raw subscription.
        self.manager
            .subscriptions()
            .skip(1)
            .map(|(_, store)| store.matches(f))
    }
    pub fn view(&self, ws: &Workspace, online: bool, monitoring: bool) -> Value {
        let entries = self.manager.subscriptions().map(|(h,store)|{
            let id = &self.owners.iter().find(|(_,handle)|*handle==h).unwrap().0;
            let delegates = ws.children(id).filter(|n|n.kind.diagnostic()).map(|n|&n.id).collect::<Vec<_>>();
            json!({"layer":id,"inherited_by":delegates,"filters":store.filters().iter().map(describe).collect::<Vec<_>>()})
        }).collect::<Vec<_>>();
        json!({
            "applied":online, "monitoring":monitoring,
            "store_capacity":STORES, "filter_capacity":ENTRIES, "stores":entries,
            "reduced":self.effective(false).iter().map(describe).collect::<Vec<_>>(),
            "combined":self.effective(monitoring).iter().map(describe).collect::<Vec<_>>()
        })
    }
}
