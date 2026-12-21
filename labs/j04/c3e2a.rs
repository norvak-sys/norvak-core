//! In-process owner for the isolated C3E.2A chain. No UI, transport or polling loop.
use crate::{
    c3c::{Controller, Receipt},
    c3d::{ExistingOnly, Export, Report},
};
use ferrum_core::engine::{Engine, Sample};
use std::{io, sync::Arc};

pub(crate) type Latest = Arc<dyn Fn() -> Option<Arc<Sample>> + Send + Sync>;

pub struct Combined {
    export: Export,
    controller: Controller,
    latest: Latest,
    exporting: bool,
    closing: bool,
}

impl Combined {
    pub fn dashboard(&self, visible: bool) -> io::Result<()> {
        self.controller.dashboard(visible)
    }
    #[cfg(test)]
    pub(crate) fn enable_temporary(&mut self, make: crate::c3d::TemporaryKey) -> io::Result<()> {
        if self.closing || self.exporting {
            return Err(io::Error::other("export unavailable"));
        }
        let read = self.latest.clone();
        self.export
            .launch_temporary(&self.controller, move || read(), make)?;
        self.exporting = true;
        Ok(())
    }
    /// Transfer the single engine. Clone any read-only dashboard handle before this call.
    pub fn attach(engine: Engine, export: Export) -> io::Result<Self> {
        let reader = engine.reader();
        let latest: Latest = Arc::new(move || (!reader.stopped()).then(|| reader.snapshot()));
        Ok(Self::bind(Controller::new(engine)?, export, latest))
    }
    pub(crate) fn bind(controller: Controller, export: Export, latest: Latest) -> Self {
        Self {
            export,
            controller,
            latest,
            exporting: false,
            closing: false,
        }
    }
    pub fn enable(&mut self, provider: impl ExistingOnly) -> io::Result<()> {
        if self.closing || self.exporting {
            return Err(io::Error::other("export unavailable"));
        }
        let read = self.latest.clone();
        self.export
            .launch(&self.controller, move || read(), provider)?;
        self.exporting = true;
        Ok(())
    }
    pub fn disable(&self) {
        self.export.request_stop()
    }
    pub fn try_export(&mut self) -> Option<Report> {
        let report = self.export.try_finish()?;
        self.exporting = false;
        Some(report)
    }
    pub fn record(&mut self, note: String) -> io::Result<Receipt> {
        if self.closing {
            return Err(io::Error::other("owner closing"));
        }
        self.controller.start(note)
    }
    pub fn mark(&self) -> bool {
        self.controller.mark()
    }
    pub fn stop_record(&self) {
        self.controller.request_stop()
    }
    pub fn try_record(&mut self) -> Option<Receipt> {
        self.controller.try_finish()
    }
    /// Close both admission gates immediately. The engine is owned until this
    /// object is released, even when a native call has not yet returned.
    pub fn request_shutdown(&mut self) {
        self.closing = true;
        self.disable();
        self.controller.request_shutdown();
    }
    /// Drain try_export first. The recording receipt is retained across shutdown.
    pub fn shutdown_finished(&self) -> bool {
        self.closing && !self.exporting && self.controller.shutdown_finished()
    }
}
impl Drop for Combined {
    fn drop(&mut self) {
        self.request_shutdown()
    }
}
