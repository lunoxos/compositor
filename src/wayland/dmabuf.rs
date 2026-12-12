use smithay::{
    backend::allocator::{Buffer, Format, dmabuf::Dmabuf},
    wayland::dmabuf::{DmabufFeedbackBuilder, DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier},
};

use crate::compositor::Lucompositor;

pub(crate) type DmabufImporter = Box<dyn FnMut(&Dmabuf) -> bool>;

impl DmabufHandler for Lucompositor {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf_state
    }

    fn dmabuf_imported(&mut self, _global: &DmabufGlobal, dmabuf: Dmabuf, notifier: ImportNotifier) {
        let imported = self.dmabuf_importer.as_mut().is_none_or(|import| import(&dmabuf));
        if imported {
            let _ = notifier.successful::<Self>();
        } else {
            tracing::debug!(size = ?dmabuf.size(), format = ?dmabuf.format(), "refused a GPU buffer the renderer cannot use");
            notifier.failed();
        }
    }
}

impl Lucompositor {
    pub(crate) fn share_gpu_buffers(
        &mut self,
        render_node: Option<u64>,
        formats: Vec<Format>,
        importer: Option<DmabufImporter>,
    ) {
        if formats.is_empty() {
            tracing::warn!("the renderer accepts no GPU buffer formats; apps will copy frames through shared memory");
            return;
        }
        let feedback = render_node.and_then(|node| match DmabufFeedbackBuilder::new(node, formats.clone()).build() {
            Ok(feedback) => Some(feedback),
            Err(error) => {
                tracing::warn!(?error, "cannot describe the GPU to apps; sharing buffers without device hints");
                None
            }
        });
        let global = match feedback {
            Some(feedback) => self
                .dmabuf_state
                .create_global_with_default_feedback::<Self>(&self.display_handle, &feedback),
            None => self
                .dmabuf_state
                .create_global::<Self>(&self.display_handle, formats.iter().copied()),
        };
        tracing::info!(formats = formats.len(), "apps can share GPU buffers");
        self.dmabuf_global = Some(global);
        self.dmabuf_importer = importer;
    }
}
