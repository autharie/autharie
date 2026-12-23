use autharie_domain::{
    CoreError,
    dataplane::{
        bootstrap::{BootstrapRequest, BootstrapTarget, ClusterBootstrapper},
        herald_identity::HeraldBinding,
        inventory::{ClusterInventory, ProvisionedResource},
        value_objects::DataPlaneId,
    },
};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::time::sleep;

#[derive(Default)]
pub(super) struct Gate {
    entered: AtomicBool,
    open: AtomicBool,
}

impl Gate {
    async fn pass(&self) {
        self.entered.store(true, Ordering::SeqCst);
        while !self.open.load(Ordering::SeqCst) {
            sleep(Duration::from_millis(1)).await;
        }
    }

    pub(super) async fn reached(&self) {
        while !self.entered.load(Ordering::SeqCst) {
            sleep(Duration::from_millis(1)).await;
        }
    }

    pub(super) fn open(&self) {
        self.open.store(true, Ordering::SeqCst);
    }
}

#[derive(Clone, Default)]
pub(super) struct FakeInventory {
    entries: Arc<Mutex<Vec<(DataPlaneId, ProvisionedResource, bool)>>>,
    refuse_record: Arc<AtomicBool>,
    record_gate: Option<Arc<Gate>>,
}

impl FakeInventory {
    pub(super) fn refusing_records() -> Self {
        let inventory = Self::default();
        inventory.refuse_record.store(true, Ordering::SeqCst);
        inventory
    }

    pub(super) fn gated_records() -> (Self, Arc<Gate>) {
        let gate = Arc::new(Gate::default());
        let inventory = Self {
            record_gate: Some(Arc::clone(&gate)),
            ..Self::default()
        };
        (inventory, gate)
    }

    pub(super) fn seed(&self, id: DataPlaneId, resource: ProvisionedResource) {
        self.entries
            .lock()
            .expect("inventory lock")
            .push((id, resource, false));
    }

    pub(super) fn all(&self) -> Vec<(ProvisionedResource, bool)> {
        self.entries
            .lock()
            .expect("inventory lock")
            .iter()
            .map(|(_, resource, released)| (resource.clone(), *released))
            .collect()
    }
}

impl ClusterInventory for FakeInventory {
    async fn record(
        &self,
        data_plane_id: &DataPlaneId,
        resource: &ProvisionedResource,
    ) -> Result<(), CoreError> {
        if let Some(gate) = &self.record_gate {
            gate.pass().await;
        }
        if self.refuse_record.load(Ordering::SeqCst) {
            return Err(CoreError::InternalError("inventory is down".to_string()));
        }
        self.entries.lock().expect("inventory lock").push((
            *data_plane_id,
            resource.clone(),
            false,
        ));
        Ok(())
    }

    async fn unreleased(
        &self,
        data_plane_id: &DataPlaneId,
    ) -> Result<Vec<ProvisionedResource>, CoreError> {
        Ok(self
            .entries
            .lock()
            .expect("inventory lock")
            .iter()
            .filter(|(id, _, released)| id == data_plane_id && !released)
            .map(|(_, resource, _)| resource.clone())
            .collect())
    }

    async fn mark_released(
        &self,
        data_plane_id: &DataPlaneId,
        resource: &ProvisionedResource,
    ) -> Result<(), CoreError> {
        for (id, entry, released) in self.entries.lock().expect("inventory lock").iter_mut() {
            if id == data_plane_id && entry == resource {
                *released = true;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Default)]
pub(super) struct FakeBootstrapper {
    calls: Arc<Mutex<Vec<(BootstrapTarget, String)>>>,
    refusing: bool,
}

impl FakeBootstrapper {
    pub(super) fn refusing() -> Self {
        Self {
            refusing: true,
            ..Self::default()
        }
    }

    pub(super) fn calls(&self) -> Vec<(BootstrapTarget, String)> {
        self.calls.lock().expect("bootstrapper lock").clone()
    }
}

impl ClusterBootstrapper for FakeBootstrapper {
    fn check(&self, _: BootstrapTarget) -> Result<(), CoreError> {
        if self.refusing {
            return Err(CoreError::InternalError("refused".to_string()));
        }
        Ok(())
    }

    async fn bootstrap(&self, request: BootstrapRequest) -> Result<HeraldBinding, CoreError> {
        self.calls
            .lock()
            .expect("bootstrapper lock")
            .push((request.target, request.kubeconfig.expose().to_string()));
        Ok(HeraldBinding {
            client_id: format!("herald-{}", request.data_plane_id),
            subject: "sa-herald".to_string(),
        })
    }
}
