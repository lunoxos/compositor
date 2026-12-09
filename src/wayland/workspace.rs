use std::collections::HashMap;

use smithay::{
    reexports::wayland_server::{
        Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
        backend::{ClientId, GlobalId},
    },
    wayland::{Dispatch2, GlobalDispatch2},
};
use wayland_protocols::ext::workspace::v1::server::{
    ext_workspace_group_handle_v1::{self, ExtWorkspaceGroupHandleV1, GroupCapabilities},
    ext_workspace_handle_v1::{
        self, ExtWorkspaceHandleV1, State as WorkspaceStateFlags, WorkspaceCapabilities,
    },
    ext_workspace_manager_v1::{self, ExtWorkspaceManagerV1},
};

use crate::compositor::Lucompositor;

/// Data attached to an `ext_workspace_manager_v1` object.
#[derive(Debug, Clone, Copy)]
pub struct WorkspaceManagerData;

/// Data attached to an `ext_workspace_group_handle_v1` object.
#[derive(Debug, Clone, Copy)]
pub struct WorkspaceGroupData;

/// Data attached to an `ext_workspace_handle_v1` object.
#[derive(Debug, Clone, Copy)]
pub struct WorkspaceHandleData {
    index: usize,
}

pub trait WorkspaceHandler: 'static {
    fn workspace_state(&mut self) -> &mut WorkspaceState;
    fn active_workspace(&self) -> usize;
    fn workspace_total(&self) -> usize;
    fn activate_workspace(&mut self, index: usize);
}

#[derive(Debug)]
pub struct WorkspaceState {
    global: GlobalId,
    managers: Vec<ExtWorkspaceManagerV1>,
    groups: HashMap<ExtWorkspaceManagerV1, ExtWorkspaceGroupHandleV1>,
    workspaces: HashMap<ExtWorkspaceManagerV1, Vec<ExtWorkspaceHandleV1>>,
    indices: HashMap<ExtWorkspaceHandleV1, usize>,
    display_handle: DisplayHandle,
}

impl WorkspaceState {
    pub fn new<D>(display_handle: &DisplayHandle) -> Self
    where
        D: GlobalDispatch<ExtWorkspaceManagerV1, WorkspaceManagerData> + 'static,
    {
        let global = display_handle.create_global::<D, ExtWorkspaceManagerV1, _>(
            1,
            WorkspaceManagerData,
        );
        Self {
            global,
            managers: Vec::new(),
            groups: HashMap::new(),
            workspaces: HashMap::new(),
            indices: HashMap::new(),
            display_handle: display_handle.clone(),
        }
    }

    pub fn global(&self) -> GlobalId {
        self.global.clone()
    }

    fn bind_manager<D>(
        &mut self,
        client: &Client,
        manager: ExtWorkspaceManagerV1,
        active: usize,
        count: usize,
    ) where
        D: Dispatch<ExtWorkspaceGroupHandleV1, WorkspaceGroupData>
            + Dispatch<ExtWorkspaceHandleV1, WorkspaceHandleData>
            + 'static,
    {
        let Ok(group) = client.create_resource::<ExtWorkspaceGroupHandleV1, _, D>(
            &self.display_handle,
            manager.version(),
            WorkspaceGroupData,
        ) else {
            return;
        };

        manager.workspace_group(&group);
        // The compositor does not create or destroy workspaces at runtime, so it
        // advertises no group capabilities.
        group.capabilities(GroupCapabilities::empty());

        let mut handles = Vec::with_capacity(count);
        for index in 0..count {
            let Ok(workspace) = client.create_resource::<ExtWorkspaceHandleV1, _, D>(
                &self.display_handle,
                manager.version(),
                WorkspaceHandleData { index },
            ) else {
                continue;
            };

            manager.workspace(&workspace);
            // Assign the workspace to the group before its properties so clients
            // that only track workspaces through `workspace_enter` keep them.
            group.workspace_enter(&workspace);
            workspace.name((index + 1).to_string());
            workspace.coordinates((index as u32).to_ne_bytes().to_vec());
            workspace.state(if index == active {
                WorkspaceStateFlags::Active
            } else {
                WorkspaceStateFlags::empty()
            });
            workspace.capabilities(WorkspaceCapabilities::Activate);

            self.indices.insert(workspace.clone(), index);
            handles.push(workspace);
        }

        manager.done();
        self.groups.insert(manager.clone(), group);
        self.workspaces.insert(manager.clone(), handles);
        self.managers.push(manager);
    }

    /// Tell every bound client which workspace is active now.
    pub fn notify_active(&mut self, active: usize) {
        self.managers.retain(|manager| manager.is_alive());
        for manager in &self.managers {
            if let Some(workspaces) = self.workspaces.get(manager) {
                for workspace in workspaces {
                    let Some(index) = self.indices.get(workspace).copied() else {
                        continue;
                    };
                    workspace.state(if index == active {
                        WorkspaceStateFlags::Active
                    } else {
                        WorkspaceStateFlags::empty()
                    });
                }
            }
            manager.done();
        }
    }

    fn remove_manager(&mut self, manager: &ExtWorkspaceManagerV1) {
        self.managers.retain(|instance| instance != manager);
        self.groups.remove(manager);
        if let Some(workspaces) = self.workspaces.remove(manager) {
            for workspace in workspaces {
                self.indices.remove(&workspace);
            }
        }
    }

    fn remove_group(&mut self, group: &ExtWorkspaceGroupHandleV1) {
        self.groups
            .retain(|_, instance| instance.id() != group.id());
    }

    fn remove_workspace(&mut self, workspace: &ExtWorkspaceHandleV1) {
        self.indices.remove(workspace);
        for workspaces in self.workspaces.values_mut() {
            workspaces.retain(|instance| instance != workspace);
        }
    }
}

impl WorkspaceHandler for Lucompositor {
    fn workspace_state(&mut self) -> &mut WorkspaceState {
        &mut self.workspace_state
    }

    fn active_workspace(&self) -> usize {
        self.active_workspace
    }

    fn workspace_total(&self) -> usize {
        if self.settings.workspaces_enabled() {
            self.workspace_count()
        } else {
            0
        }
    }

    fn activate_workspace(&mut self, index: usize) {
        self.switch_workspace(index);
    }
}

impl<D> GlobalDispatch2<ExtWorkspaceManagerV1, D> for WorkspaceManagerData
where
    D: WorkspaceHandler
        + Dispatch<ExtWorkspaceManagerV1, WorkspaceManagerData>
        + Dispatch<ExtWorkspaceGroupHandleV1, WorkspaceGroupData>
        + Dispatch<ExtWorkspaceHandleV1, WorkspaceHandleData>,
{
    fn bind(
        &self,
        state: &mut D,
        _display_handle: &DisplayHandle,
        client: &Client,
        resource: New<ExtWorkspaceManagerV1>,
        data_init: &mut DataInit<'_, D>,
    ) {
        let manager = data_init.init(resource, WorkspaceManagerData);
        let active = state.active_workspace();
        let count = state.workspace_total();
        state
            .workspace_state()
            .bind_manager::<D>(client, manager, active, count);
    }
}

impl<D> Dispatch2<ExtWorkspaceManagerV1, D> for WorkspaceManagerData
where
    D: WorkspaceHandler,
{
    fn request(
        &self,
        state: &mut D,
        _client: &Client,
        manager: &ExtWorkspaceManagerV1,
        request: ext_workspace_manager_v1::Request,
        _display_handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, D>,
    ) {
        match request {
            ext_workspace_manager_v1::Request::Commit => {}
            ext_workspace_manager_v1::Request::Stop => {
                manager.finished();
                state.workspace_state().remove_manager(manager);
            }
            _ => {}
        }
    }

    fn destroyed(&self, state: &mut D, _client: ClientId, manager: &ExtWorkspaceManagerV1) {
        state.workspace_state().remove_manager(manager);
    }
}

impl<D> Dispatch2<ExtWorkspaceGroupHandleV1, D> for WorkspaceGroupData
where
    D: WorkspaceHandler,
{
    fn request(
        &self,
        state: &mut D,
        _client: &Client,
        group: &ExtWorkspaceGroupHandleV1,
        request: ext_workspace_group_handle_v1::Request,
        _display_handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, D>,
    ) {
        match request {
            // Not advertised in `GroupCapabilities`, so these are ignored.
            ext_workspace_group_handle_v1::Request::CreateWorkspace { .. } => {}
            ext_workspace_group_handle_v1::Request::Destroy => {
                state.workspace_state().remove_group(group);
            }
            _ => {}
        }
    }

    fn destroyed(&self, state: &mut D, _client: ClientId, group: &ExtWorkspaceGroupHandleV1) {
        state.workspace_state().remove_group(group);
    }
}

impl<D> Dispatch2<ExtWorkspaceHandleV1, D> for WorkspaceHandleData
where
    D: WorkspaceHandler,
{
    fn request(
        &self,
        state: &mut D,
        _client: &Client,
        workspace: &ExtWorkspaceHandleV1,
        request: ext_workspace_handle_v1::Request,
        _display_handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, D>,
    ) {
        match request {
            ext_workspace_handle_v1::Request::Activate => {
                state.activate_workspace(self.index);
            }
            ext_workspace_handle_v1::Request::Destroy => {
                state.workspace_state().remove_workspace(workspace);
            }
            // Deactivate/assign/remove are not advertised in `WorkspaceCapabilities`.
            _ => {}
        }
    }

    fn destroyed(&self, state: &mut D, _client: ClientId, workspace: &ExtWorkspaceHandleV1) {
        state.workspace_state().remove_workspace(workspace);
    }
}
