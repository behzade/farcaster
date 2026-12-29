use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

#[derive(Clone, Debug)]
pub struct WorkerConcurrency {
    maximum: usize,
    active: Arc<Mutex<usize>>,
    profiles: Arc<Mutex<BTreeMap<String, (usize, usize)>>>,
}

impl WorkerConcurrency {
    pub fn new(maximum: usize) -> Self {
        Self {
            maximum,
            active: Arc::new(Mutex::new(0)),
            profiles: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }

    pub fn reserve(&self) -> Result<WorkerSlot, String> {
        self.reserve_slot(None)
    }

    pub fn set_profile_limits(
        &self,
        limits: impl IntoIterator<Item = (String, usize)>,
    ) -> Result<(), String> {
        let mut profiles = self
            .profiles
            .lock()
            .map_err(|_| "worker profile slots are unavailable")?;
        for (name, limit) in limits {
            let active = profiles.get(&name).map_or(0, |(_, active)| *active);
            profiles.insert(name, (limit, active));
        }
        Ok(())
    }

    pub fn reserve_profile(&self, name: &str) -> Result<WorkerSlot, String> {
        self.reserve_slot(Some(name))
    }

    fn reserve_slot(&self, profile: Option<&str>) -> Result<WorkerSlot, String> {
        let slot = WorkerSlot(Arc::new(SlotState {
            concurrency: self.clone(),
            status: Mutex::new(SlotStatus::Idle),
            profile: profile.map(str::to_owned),
        }));
        if slot.try_activate() {
            return Ok(slot);
        }
        Err(match profile {
            Some(name) => format!("worker profile '{name}' is full"),
            None => format!(
                "worker pool is full (maximum {} active workers)",
                self.maximum
            ),
        })
    }
}

#[derive(Clone, Debug)]
pub struct WorkerSlot(Arc<SlotState>);

#[derive(Debug)]
struct SlotState {
    concurrency: WorkerConcurrency,
    status: Mutex<SlotStatus>,
    profile: Option<String>,
}

#[derive(Debug, PartialEq)]
enum SlotStatus {
    Idle,
    Active,
    Retired,
}

impl WorkerSlot {
    pub fn is_active(&self) -> bool {
        self.0
            .status
            .lock()
            .is_ok_and(|status| *status == SlotStatus::Active)
    }

    // Peer delivery may try to reactivate an idle worker without the pool lock.
    pub(super) fn try_retire_all<'a>(slots: impl Iterator<Item = &'a Self>) -> bool {
        // Lock the whole batch before changing any slot. If a peer is waking
        // one worker, leave the rest of the family available too.
        let mut idle = Vec::new();
        for slot in slots {
            let Ok(status) = slot.0.status.try_lock() else {
                return false;
            };
            if *status != SlotStatus::Idle {
                return false;
            }
            idle.push(status);
        }
        for mut status in idle {
            *status = SlotStatus::Retired;
        }
        true
    }

    pub fn try_activate(&self) -> bool {
        let Ok(mut status) = self.0.status.lock() else {
            return false;
        };
        if *status != SlotStatus::Idle {
            return *status == SlotStatus::Active;
        }
        if let Some(profile) = &self.0.profile {
            let Ok(mut profiles) = self.0.concurrency.profiles.lock() else {
                return false;
            };
            let (limit, count) = profiles.entry(profile.clone()).or_insert((10, 0));
            if *count >= *limit {
                return false;
            }
            *count += 1;
        } else {
            let Ok(mut count) = self.0.concurrency.active.lock() else {
                return false;
            };
            if *count >= self.0.concurrency.maximum {
                return false;
            }
            *count += 1;
        }
        *status = SlotStatus::Active;
        true
    }

    pub fn release(&self) {
        if let Ok(mut status) = self.0.status.lock()
            && *status == SlotStatus::Active
        {
            self.0.release_count();
            *status = SlotStatus::Idle;
        }
    }
}

impl Drop for SlotState {
    fn drop(&mut self) {
        if self
            .status
            .get_mut()
            .is_ok_and(|status| *status == SlotStatus::Active)
        {
            self.release_count();
        }
    }
}

impl SlotState {
    fn release_count(&self) {
        if let Some(profile) = &self.profile {
            if let Ok(mut profiles) = self.concurrency.profiles.lock()
                && let Some((_, count)) = profiles.get_mut(profile)
            {
                *count -= 1;
            }
        } else if let Ok(mut count) = self.concurrency.active.lock() {
            *count -= 1;
        }
    }
}

#[cfg(test)]
#[path = "concurrency_tests.rs"]
mod tests;
