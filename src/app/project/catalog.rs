use super::*;
use crate::app::mobile_sessions::{
    RelayAccess, cache_machine_data, cached_checkouts, directory, machine_name, request_machine,
    saved_machines,
};
use farcaster_pairing::{
    DeviceId, Error,
    sessions::{
        CheckoutCatalog, ProjectCheckouts, ProjectId, RemoteRequest, RemoteResponse, Update,
    },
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
    status: MachineStatus,
}

#[derive(Clone, Copy, PartialEq)]
enum MachineStatus {
    Online,
    Offline,
    Incompatible(Update),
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
    status: MachineStatus,
    pub(in crate::app) checkouts: ProjectCheckouts,
}

impl ProjectMachineCheckouts {
    pub(in crate::app) fn is_online(&self) -> bool {
        self.status == MachineStatus::Online
    }

    pub(in crate::app) fn label(&self) -> String {
        match (self.machine, self.status) {
            (None, _) => format!("{} · This machine", self.name),
            (_, MachineStatus::Offline) => format!("{} · Last seen", self.name),
            (_, MachineStatus::Incompatible(_)) => format!("{} · Update required", self.name),
            (_, MachineStatus::Online) => self.name.clone(),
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
        let local = self
            .local
            .iter()
            .map(|catalog| (None, MachineStatus::Online, catalog));
        let remote = self.machines.iter().filter_map(|machine| {
            Some((
                Some(machine.device),
                machine.status,
                machine.catalog.as_ref()?,
            ))
        });
        for (machine, status, catalog) in local.chain(remote) {
            for checkouts in &catalog.projects {
                let row = rows.entry(checkouts.uid).or_insert_with(|| CatalogProject {
                    uid: checkouts.uid,
                    name: checkouts.name.clone(),
                    machines: Vec::new(),
                });
                row.machines.push(ProjectMachineCheckouts {
                    machine,
                    name: catalog.machine_name.clone(),
                    status,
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

    pub(in crate::app) fn machine_problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        let mut offline = Vec::new();
        for machine in &self.machines {
            if machine.status == MachineStatus::Online
                || self.refreshes.contains_key(&machine.device)
            {
                continue;
            }
            let name = machine.catalog.as_ref().map_or_else(
                || {
                    machine.address.map_or_else(
                        || machine.device.fmt_short().to_string(),
                        |address| address.to_string(),
                    )
                },
                |catalog| catalog.machine_name.clone(),
            );
            match machine.status {
                MachineStatus::Incompatible(Update::Server) => {
                    problems.push(format!("Update Farcaster on {name} to connect."))
                }
                MachineStatus::Incompatible(Update::Client) => {
                    problems.push(format!("Update Farcaster here to connect to {name}."))
                }
                MachineStatus::Incompatible(Update::ServerForFeature) => {
                    problems.push(format!("Update Farcaster on {name} to see its projects."))
                }
                MachineStatus::Incompatible(Update::ClientForFeature) => {
                    problems.push(format!("Update Farcaster here to see projects on {name}."))
                }
                MachineStatus::Offline => offline.push(name),
                MachineStatus::Online => {}
            }
        }
        if !offline.is_empty() {
            problems.push(format!("Unavailable: {}", offline.join(", ")));
        }
        problems
    }
}

pub(in crate::app) fn checkout_catalog(paths: Vec<PathBuf>) -> Result<CheckoutCatalog, String> {
    let mut store = locations::open_store()?;
    let paths: Vec<_> = paths
        .into_iter()
        .filter_map(|path| path.canonicalize().ok())
        .filter(|path| path.is_dir())
        .collect();
    let locations = store.catalog_project_locations(&paths)?;
    let mut seen = std::collections::HashSet::new();
    let mut projects = Vec::new();
    for path in paths {
        let location = locations
            .get(&path)
            .ok_or_else(|| format!("Project unavailable: {}", path.display()))?;
        if !seen.insert(location.uid) {
            continue;
        }
        let default_path = location.default_path.to_string_lossy().into_owned();
        let mut paths: Vec<_> = store
            .available_default_directories(location)?
            .into_iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        if !paths.contains(&default_path) {
            paths.push(default_path.clone());
        }
        projects.push(ProjectCheckouts {
            uid: ProjectId(location.uid),
            name: location.name.clone(),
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
                .and_then(|base| cached_checkouts(base, device));
            MachineCatalog {
                device,
                address: peer.addresses.first().copied(),
                catalog,
                status: MachineStatus::Offline,
            }
        })
        .collect()
}

fn cache_machine(device: DeviceId, catalog: &CheckoutCatalog) -> Result<(), Error> {
    cache_machine_data(device, format!("checkouts-{device}.cbor"), catalog)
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

impl ProjectState {
    fn remember_local_checkouts(&mut self, catalog: &CheckoutCatalog) -> bool {
        let mut changed = false;
        for project in &catalog.projects {
            for path in &project.paths {
                let path = Path::new(path);
                let default = Path::new(&project.default_path);
                if self.default_for(path) != default {
                    self.defaults.insert(path.to_owned(), default.to_owned());
                    changed = true;
                }
                if let Some(uid) = self.remote_ids.get_mut(path) {
                    *uid = project.uid.0;
                }
                if self.names.get(path) != Some(&project.name) {
                    self.names.insert(path.to_owned(), project.name.clone());
                    changed = true;
                }
            }
        }
        changed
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
                if let Ok(local) = &local
                    && app.project.remember_local_checkouts(local)
                {
                    app.notify_session_rail(cx);
                }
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
                app.refresh_project_picker(window, cx);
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
                            match result {
                                Ok((address, feed)) => app.apply_paired_project_catalog(
                                    device, address, feed, window, cx,
                                ),
                                Err(error) => {
                                    machine.status = match error {
                                        Error::Incompatible(update) => {
                                            MachineStatus::Incompatible(update)
                                        }
                                        _ => MachineStatus::Offline,
                                    };
                                    catalog.rebuild_rows();
                                    app.refresh_project_picker(window, cx);
                                    app.refresh_project_panel(window, cx);
                                }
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
            machine.status = MachineStatus::Online;
            machine.address = address;
            machine.catalog = Some(feed);
        } else {
            catalog.machines.push(MachineCatalog {
                device,
                address,
                catalog: Some(feed),
                status: MachineStatus::Online,
            });
        }
        catalog.rebuild_rows();
        self.refresh_project_picker(window, cx);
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
            machine.status = MachineStatus::Offline;
        }
        catalog.rebuild_rows();
        self.refresh_project_picker(window, cx);
        self.refresh_project_panel(window, cx);
        cx.notify();
    }
}

#[cfg(test)]
#[path = "catalog_tests.rs"]
mod tests;
