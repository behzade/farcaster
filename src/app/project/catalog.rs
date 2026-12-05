use super::*;
use crate::app::mobile_sessions::{
    RelayAccess, cache_machine_data, directory, machine_name, request_machine, saved_machines,
};
use farcaster_pairing::{
    DeviceId, Error,
    sessions::{CheckoutCatalog, ProjectCheckouts, ProjectId, RemoteRequest, RemoteResponse},
};
use std::net::Ipv4Addr;

#[derive(Default)]
pub(in crate::app) struct ProjectCatalog {
    pub(in crate::app) rows: Vec<CatalogProject>,
    pub(in crate::app) loading: Option<(Vec<PathBuf>, Task<()>)>,
    pub(in crate::app) saving_defaults: HashMap<ProjectId, Task<()>>,
    pub(in crate::app) error: Option<String>,
    pub(super) local: Option<CheckoutCatalog>,
    machines: Vec<MachineCatalog>,
    refreshes: HashMap<DeviceId, Task<()>>,
    pub(super) refresh_machines_on_load: bool,
}

struct MachineCatalog {
    device: DeviceId,
    address: Option<Ipv4Addr>,
    catalog: Option<CheckoutCatalog>,
    online: bool,
}

pub(in crate::app) struct CatalogProject {
    pub(in crate::app) uid: ProjectId,
    pub(in crate::app) name: String,
    pub(in crate::app) machines: Vec<ProjectMachineCheckouts>,
}

#[derive(Clone)]
pub(in crate::app) struct ProjectMachineCheckouts {
    pub(in crate::app) machine: Option<DeviceId>,
    pub(in crate::app) name: String,
    online: bool,
    pub(in crate::app) checkouts: ProjectCheckouts,
}

impl ProjectMachineCheckouts {
    pub(in crate::app) fn is_online(&self) -> bool {
        self.online
    }

    pub(in crate::app) fn label(&self) -> String {
        match (self.machine, self.online) {
            (None, _) => format!("{} · This machine", self.name),
            (_, false) => format!("{} · Last seen", self.name),
            _ => self.name.clone(),
        }
    }
}

impl CatalogProject {
    pub(in crate::app) fn local_checkout(&self) -> Option<&ProjectCheckouts> {
        self.machines
            .iter()
            .find(|machine| machine.machine.is_none())
            .map(|machine| &machine.checkouts)
    }

    pub(in crate::app) fn matches(&self, query: &str) -> bool {
        self.name.to_lowercase().contains(query)
            || self.machines.iter().any(|machine| {
                machine.name.to_lowercase().contains(query)
                    || machine
                        .checkouts
                        .paths
                        .iter()
                        .any(|path| path.to_lowercase().contains(query))
            })
    }
}

impl ProjectCatalog {
    pub(super) fn rebuild_rows(&mut self) {
        let mut rows = HashMap::<_, CatalogProject>::new();
        let local = self.local.iter().map(|catalog| (None, true, catalog));
        let remote = self.machines.iter().filter_map(|machine| {
            Some((
                Some(machine.device),
                machine.online,
                machine.catalog.as_ref()?,
            ))
        });
        for (machine, online, catalog) in local.chain(remote) {
            for checkouts in &catalog.projects {
                let row = rows.entry(checkouts.uid).or_insert_with(|| CatalogProject {
                    uid: checkouts.uid,
                    name: checkouts.name.clone(),
                    machines: Vec::new(),
                });
                row.machines.push(ProjectMachineCheckouts {
                    machine,
                    name: catalog.machine_name.clone(),
                    online,
                    checkouts: checkouts.clone(),
                });
            }
        }
        self.rows = rows.into_values().collect();
        self.rows
            .sort_by_cached_key(|row| (row.name.to_lowercase(), row.uid.0));
    }

    pub(in crate::app) fn has_local_catalog(&self) -> bool {
        self.local.is_some()
    }

    pub(super) fn refreshing_machine(&self, device: DeviceId) -> bool {
        self.refreshes.contains_key(&device)
    }

    pub(in crate::app) fn local_checkout(&self, uid: ProjectId) -> Option<&ProjectCheckouts> {
        self.rows
            .iter()
            .find(|row| row.uid == uid)?
            .local_checkout()
    }

    pub(in crate::app) fn unavailable_machines(&self) -> Vec<String> {
        self.machines
            .iter()
            .filter(|machine| !machine.online && !self.refreshes.contains_key(&machine.device))
            .map(|machine| {
                machine.catalog.as_ref().map_or_else(
                    || {
                        machine.address.map_or_else(
                            || machine.device.to_string(),
                            |address| address.to_string(),
                        )
                    },
                    |catalog| catalog.machine_name.clone(),
                )
            })
            .collect()
    }
}

pub(in crate::app) fn checkout_catalog(paths: Vec<PathBuf>) -> Result<CheckoutCatalog, String> {
    let mut store = locations::open_store()?;
    let paths: Vec<_> = paths
        .into_iter()
        .filter_map(|path| path.canonicalize().ok())
        .filter(|path| path.is_dir())
        .collect();
    for path in &paths {
        store.project_location(path)?;
    }
    let mut seen = std::collections::HashSet::new();
    let mut projects = Vec::new();
    for path in paths {
        let Some(location) = store.known_project_location(&path)? else {
            continue;
        };
        if !seen.insert(location.uid) {
            continue;
        }
        let default_path = location.default_path.to_string_lossy().into_owned();
        let mut paths: Vec<_> = store
            .available_default_directories(&location)?
            .into_iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        if !paths.contains(&default_path) {
            paths.push(default_path.clone());
        }
        projects.push(ProjectCheckouts {
            uid: ProjectId(location.uid),
            name: location.name,
            default_path,
            paths,
        });
    }
    Ok(CheckoutCatalog {
        machine_name: machine_name(),
        projects,
    })
}

fn cached_machines() -> Vec<MachineCatalog> {
    let base = directory().ok();
    saved_machines()
        .into_iter()
        .map(|(device, peer)| {
            let catalog = base
                .as_ref()
                .and_then(|base| std::fs::read(base.join(format!("checkouts-{device}.json"))).ok())
                .and_then(|bytes| serde_json::from_slice(&bytes).ok());
            MachineCatalog {
                device,
                address: peer.addresses.first().copied(),
                catalog,
                online: false,
            }
        })
        .collect()
}

fn cache_machine(device: DeviceId, catalog: &CheckoutCatalog) -> Result<(), Error> {
    cache_machine_data(device, format!("checkouts-{device}.json"), catalog)
}

async fn remote_checkout_catalog(
    device: DeviceId,
    relay: RelayAccess,
) -> Result<(Option<Ipv4Addr>, CheckoutCatalog), Error> {
    match request_machine(device, RemoteRequest::ProjectCheckouts, None, relay).await? {
        (address, RemoteResponse::ProjectCheckouts(catalog)) => Ok((address, catalog)),
        _ => Err(Error::Protocol),
    }
}

impl FarcasterApp {
    pub(in crate::app) fn project_catalog_paths(&self) -> Vec<PathBuf> {
        let mut paths = self.project.registered.clone();
        if !self.project.excluded.contains(&self.project.path) {
            crate::projects::add_unique(&mut paths, self.project.path.clone());
        }
        paths
    }

    pub(in crate::app) fn refresh_project_catalog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.project.catalog.refresh_machines_on_load = true;
        self.warm_project_catalog(window, cx);
    }

    pub(in crate::app) fn warm_project_catalog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = self.project_catalog_paths();
        let catalog = &mut self.project.catalog;
        if !catalog.saving_defaults.is_empty()
            || catalog
                .loading
                .as_ref()
                .is_some_and(|(requested, _)| *requested == paths)
        {
            return;
        }
        let requested = paths.clone();
        let load = cx.background_spawn(async move { (checkout_catalog(paths), cached_machines()) });
        let load = cx.spawn_in(window, async move |weak, cx| {
            let (local, machines) = load.await;
            let _ = weak.update_in(cx, |app, window, cx| {
                let catalog = &mut app.project.catalog;
                catalog.loading = None;
                match local {
                    Ok(local) => {
                        catalog.local = Some(local);
                        catalog.error = None;
                    }
                    Err(error) => catalog.error = Some(error),
                }
                let mut previous = std::mem::take(&mut catalog.machines);
                catalog.machines = machines
                    .into_iter()
                    .map(|machine| {
                        let index = previous.iter().position(|old| old.device == machine.device);
                        index.map_or(machine, |index| previous.swap_remove(index))
                    })
                    .collect();
                for machine in previous {
                    catalog.refreshes.remove(&machine.device);
                }
                catalog.rebuild_rows();
                if std::mem::take(&mut catalog.refresh_machines_on_load) {
                    app.refresh_paired_project_catalogs(window, cx);
                }
                app.refresh_new_session_picker(window, cx);
                app.refresh_project_panel(window, cx);
                cx.notify();
            });
        });
        self.project.catalog.loading = Some((requested, load));
    }

    fn refresh_paired_project_catalogs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let relay = self.relay_access();
        let catalog = &mut self.project.catalog;
        for machine in &catalog.machines {
            let device = machine.device;
            catalog.refreshes.entry(device).or_insert_with(|| {
                let relay = relay.clone();
                cx.spawn_in(window, async move |weak, cx| {
                    let result =
                        farcaster_pairing::run(remote_checkout_catalog(device, relay)).await;
                    let _ = weak.update_in(cx, |app, window, cx| {
                        let catalog = &mut app.project.catalog;
                        catalog.refreshes.remove(&device);
                        if let Some(machine) =
                            catalog.machines.iter_mut().find(|m| m.device == device)
                        {
                            machine.online = result.is_ok();
                            if let Ok((address, feed)) = result {
                                app.apply_paired_project_catalog(device, address, feed, window, cx);
                            } else {
                                catalog.rebuild_rows();
                                app.refresh_new_session_picker(window, cx);
                                app.refresh_project_panel(window, cx);
                            }
                        }
                        cx.notify();
                    });
                })
            });
        }
    }

    pub(in crate::app) fn apply_paired_project_catalog(
        &mut self,
        device: DeviceId,
        address: Option<Ipv4Addr>,
        feed: CheckoutCatalog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = cache_machine(device, &feed) {
            zlog::warn!("Could not cache project checkouts: {error}");
        }
        let catalog = &mut self.project.catalog;
        catalog.refreshes.remove(&device);
        if let Some(machine) = catalog
            .machines
            .iter_mut()
            .find(|machine| machine.device == device)
        {
            machine.online = true;
            machine.address = address;
            machine.catalog = Some(feed);
        } else {
            catalog.machines.push(MachineCatalog {
                device,
                address,
                catalog: Some(feed),
                online: true,
            });
        }
        catalog.rebuild_rows();
        self.refresh_new_session_picker(window, cx);
        self.refresh_project_panel(window, cx);
    }

    pub(in crate::app) fn remove_project_catalog_machine(&mut self, device: DeviceId) {
        self.project.panel.git.remove_machine(device);
        let catalog = &mut self.project.catalog;
        // A load started before forgetting this machine may still contain its route.
        catalog.loading = None;
        catalog.refreshes.remove(&device);
        catalog.machines.retain(|machine| machine.device != device);
        catalog.rebuild_rows();
    }

    pub(in crate::app) fn linked_address_disabled(
        &mut self,
        device: DeviceId,
        address: Ipv4Addr,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let catalog = &mut self.project.catalog;
        catalog.refreshes.remove(&device);
        if let Some(machine) = catalog
            .machines
            .iter_mut()
            .find(|machine| machine.device == device && machine.address == Some(address))
        {
            machine.online = false;
        }
        catalog.rebuild_rows();
        self.refresh_new_session_picker(window, cx);
        self.refresh_project_panel(window, cx);
        cx.notify();
    }
}

#[cfg(test)]
#[path = "catalog_tests.rs"]
mod tests;
