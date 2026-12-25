//! Desktop composition root. All exits drain this same owner.
use crate::{
    c3c::Controller,
    c3d::Approval,
    c3d::{Export, Report},
    c3e2a::Combined,
    connection::{Native, Pairing, Settings},
    engine::{Engine, Reader, Sample},
    j04::key::CONNECTION_KEY,
};
use std::{
    io,
    path::PathBuf,
    sync::{Arc, Mutex},
};

pub struct Runtime {
    pub owner: Combined,
    engine: Arc<Mutex<Engine>>,
    reader: Reader,
    visible: bool,
    pub directory: Option<PathBuf>,
    pub exporting: bool,
    pub stopping: bool,
    pub message: String,
    pairing: Option<Pairing>,
    pub persistence_error: Option<String>,
    #[cfg(test)]
    lab: bool,
}
impl Runtime {
    pub fn attach(engine: Engine) -> io::Result<Self> {
        let loaded = Settings::load();
        let settings = loaded.as_ref().cloned().unwrap_or_default();
        let directory = settings.directory.clone();
        let export = match (settings.pair, directory.as_ref()) {
            (Some(pair), Some(dir)) => Export::paired(
                dir.clone(),
                Approval {
                    name: CONNECTION_KEY.into(),
                    fingerprint: pair.fingerprint,
                },
                pair.id,
            )?,
            _ => Export::unpaired(directory.clone().unwrap_or_default()),
        };
        let mut r = Self::compose(engine, directory, export, settings.pair)?;
        if let Err(e) = loaded {
            r.persistence_error = Some(format!("Einstellungen nicht geladen · Export aus · {e}"))
        }
        if settings.enabled {
            if let Err(e) = r.launch() {
                r.clear_activation();
                r.message = format!("Export nicht gestartet · {e}");
            }
        }
        Ok(r)
    }
    #[cfg(test)]
    pub(crate) fn in_directory(engine: Engine, directory: PathBuf) -> io::Result<Self> {
        let mut r = Self::compose(
            engine,
            Some(directory.clone()),
            Export::temporary(directory),
            None,
        )?;
        r.lab = true;
        Ok(r)
    }
    fn compose(
        engine: Engine,
        directory: Option<PathBuf>,
        export: Export,
        pairing: Option<Pairing>,
    ) -> io::Result<Self> {
        let reader = engine.reader();
        let engine = Arc::new(Mutex::new(engine));
        let controller = Controller::from_shared(engine.clone())?;
        let source = reader.clone();
        let host = engine.clone();
        let owner = Combined::bind(
            controller,
            export,
            Arc::new(move || {
                if source.stopped() || host.lock().unwrap().stopped() {
                    return None;
                }
                Some(source.snapshot())
            }),
        );
        Ok(Self {
            owner,
            engine,
            reader,
            visible: false,
            directory,
            exporting: false,
            stopping: false,
            message: String::new(),
            pairing,
            persistence_error: None,
            #[cfg(test)]
            lab: false,
        })
    }
    pub fn set_visible(&mut self, visible: bool) {
        if visible != self.visible {
            match self.owner.dashboard(visible) {
                Ok(()) => self.visible = visible,
                Err(e) => self.message = e.to_string(),
            }
        }
    }
    pub fn snapshot(&self) -> Arc<Sample> {
        self.reader.snapshot()
    }
    pub fn stopped(&self) -> bool {
        self.engine.lock().unwrap().stopped()
    }
    pub fn gpu_finished(&self) -> bool {
        self.engine.lock().unwrap().gpu_finished()
    }
    pub fn reconnect(&mut self) -> io::Result<()> {
        self.engine.lock().unwrap().reconnect()
    }
    pub fn paired(&self) -> bool {
        self.pairing.is_some()
    }
    fn remember(&self, enabled: bool) -> io::Result<()> {
        #[cfg(test)]
        if self.lab {
            return Ok(());
        }
        let mut s = Settings::load()?;
        if self.pairing.is_none() || self.pairing != s.pair {
            return Err(io::Error::other("J04-Bindung fehlt oder wurde geändert"));
        }
        let new = Settings {
            enabled,
            ..s.clone()
        };
        s.change(new)
    }
    fn launch(&mut self) -> io::Result<()> {
        if !self.paired() {
            return Err(io::Error::other("J04 nicht eingerichtet"));
        }
        let directory = self
            .directory
            .clone()
            .ok_or_else(|| io::Error::other("Wallpaper-Zielverzeichnis nicht konfiguriert"))?;
        self.owner.enable(Native::new(directory))?;
        self.exporting = true;
        self.message = "J04SIG2 · Export angefordert".into();
        Ok(())
    }
    pub fn enable(&mut self) -> io::Result<()> {
        #[cfg(test)]
        if self.lab {
            self.owner
                .enable_temporary(|| Ok(Box::new(crate::volatile::Pair::ephemeral()?)))?;
            self.exporting = true;
            return Ok(());
        }
        if self.exporting {
            return Err(io::Error::other("Export läuft bereits"));
        }
        self.remember(true)?;
        self.persistence_error = None;
        self.launch().inspect_err(|_| self.clear_activation())
    }
    fn clear_activation(&mut self) {
        if let Err(e) = self.remember(false) {
            self.persistence_error=Some(format!("Export aus konnte nicht gespeichert werden. Vor Neustart Einstellungen prüfen · {e}"));
        }
    }
    pub fn disable(&mut self) {
        self.stop_worker();
        self.clear_activation();
    }
    fn stop_worker(&mut self) {
        if self.exporting {
            self.owner.disable();
            self.stopping = true;
            self.message = "Export endet …".into();
        }
    }
    pub fn update(&mut self) -> Option<Report> {
        if !self.exporting {
            return None;
        }
        let report = self.owner.try_export()?;
        self.exporting = false;
        self.stopping = false;
        if report.failure.is_some() {
            self.clear_activation();
        }
        self.message = match &report.failure {
            Some(e) => format!("Export gestoppt · {e}"),
            None => format!(
                "Export aus · {} Rahmen in dieser Sitzung geschrieben{}",
                report.writes,
                if report.recovered > 0 {
                    " · Rest eines abgebrochenen Schreibens entfernt"
                } else {
                    ""
                }
            ),
        };
        Some(report)
    }
    pub fn shutdown(&mut self) {
        self.stop_worker();
        self.owner.request_shutdown();
    }
}
