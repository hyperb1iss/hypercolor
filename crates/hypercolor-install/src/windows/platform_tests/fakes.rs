//! An in-memory machine whose every effect is a numbered boundary a test
//! can crash at, over a real store with real unit directories.

use std::cell::RefCell;
use std::fs;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use hypercolor_platform_fs::ReadOnlyDirectoryAuthority;
use sha2::{Digest as _, Sha256};

use crate::release_selection::encode_active_pointer;
use crate::windows::{
    BootstrapSlot, ReleaseRecords, UpdateServiceConfig, WINDOWS_APP_PROGRAM,
    WINDOWS_BOOTSTRAP_PROGRAM, WINDOWS_BROKER_PROGRAM, WINDOWS_DAEMON_PROGRAM, WindowsAppStart,
    WindowsBrokerObservation, WindowsFileIdentity, WindowsFirewallObservation, WindowsFirewallRule,
    WindowsInstallConfig, WindowsInstallExecutor, WindowsProcessId, WindowsProcessImage,
    WindowsRunningProcess, WindowsRuntimeObservation, WindowsSessionHost, WindowsUnitBinding,
    install_bootstrap, restore_bootstrap, select_app_release,
};
use crate::{
    InstallLock, InstallPlatformError, InstallStore, LocalHttpResponse, UnitId, UnitRecord,
};

pub(super) const UNITS_ROOT: &str = r"C:\Program Files\Hypercolor\units";
pub(super) const PRIOR_VERSION: &str = "0.9.0";
pub(super) const CANDIDATE_VERSION: &str = "0.9.1";
pub(super) const VOLUME: u64 = 0x1234;

/// The unwinding payload of a simulated crash.
#[derive(Debug)]
pub(super) struct Crash;

#[derive(Debug, Default)]
pub(super) struct Boundaries {
    pub(super) passed: usize,
    pub(super) crash_at: Option<usize>,
    /// Every boundary passed, in order: entry `n - 1` is boundary `n`.
    pub(super) log: Vec<String>,
    /// How many boundaries had passed at each registry flush.
    pub(super) flushes: Vec<usize>,
    /// Every boundary and every look at what runs, counted together.
    pub(super) moments: usize,
    /// The moment of each boundary in `log`.
    pub(super) log_moments: Vec<usize>,
    /// The moments somebody opens the app at, and the machine they use.
    pub(super) opens: Option<(Range<usize>, SharedWorld)>,
}

pub(super) type SharedBoundaries = Arc<Mutex<Boundaries>>;

pub(super) fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Run `body`, turning a simulated crash into `Err(Crash)`.
pub(super) fn survive<R>(body: impl FnOnce() -> R) -> Result<R, Crash> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(body)) {
        Ok(result) => Ok(result),
        Err(payload) => match payload.downcast::<Crash>() {
            Ok(_) => Err(Crash),
            Err(payload) => std::panic::resume_unwind(payload),
        },
    }
}

/// Pass one moment, at which somebody opens the app when the test asked
/// for it.
fn moment(boundaries: &SharedBoundaries) {
    let desktop = {
        let mut boundaries = lock(boundaries);
        boundaries.moments += 1;
        let now = boundaries.moments;
        boundaries
            .opens
            .as_ref()
            .filter(|(at, _)| at.contains(&now))
            .map(|(_, world)| Arc::clone(world))
    };
    if let Some(world) = desktop {
        lock(&world).open_app();
    }
}

/// Pass one boundary, crashing there when the test asked for it.
pub(super) fn boundary(boundaries: &SharedBoundaries, label: &str) {
    moment(boundaries);
    let crash = {
        let mut boundaries = lock(boundaries);
        boundaries.passed += 1;
        boundaries.log.push(label.to_owned());
        let moment = boundaries.moments;
        boundaries.log_moments.push(moment);
        boundaries.crash_at == Some(boundaries.passed)
    };
    if crash {
        std::panic::resume_unwind(Box::new(Crash));
    }
}

/// The path `unit` keeps `member` at.
pub(super) fn member_path(unit: &UnitId, member: &str) -> String {
    WindowsInstallConfig::new(UNITS_ROOT).member_path(unit, member)
}

/// The identity of a unit member on the fake volume: a function of where it
/// lives, the way a retained immutable unit's file identity is.
pub(super) fn identity_of(path: &str) -> WindowsFileIdentity {
    let digest = hex::encode(Sha256::digest(path.as_bytes()));
    WindowsFileIdentity {
        volume_serial: VOLUME,
        file_id: digest[..32].to_owned(),
        sha256: digest,
    }
}

/// The update service's registration and its two bootstrap slots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Bootstrap {
    pub(super) image: BootstrapSlot,
    pub(super) fallback: BootstrapSlot,
    pub(super) slot_a: String,
    pub(super) slot_b: String,
}

impl Bootstrap {
    pub(super) fn held(&self, slot: BootstrapSlot) -> &str {
        match slot {
            BootstrapSlot::A => &self.slot_a,
            BootstrapSlot::B => &self.slot_b,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Broker {
    /// The registered command line, quoted the way the service control
    /// manager holds it.
    pub(super) image: String,
    pub(super) process: Option<WindowsProcessId>,
}

/// What the registry's `SYSTEM` hive holds on disk: the update service's
/// image and failure action, the broker's image and the firewall's rules.
/// Windows writes the hive lazily, so a power cut leaves exactly this.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Hive {
    bootstrap: Option<(BootstrapSlot, BootstrapSlot)>,
    broker: Option<String>,
    firewall: Option<WindowsFirewallObservation>,
}

/// The records as the stable launcher reads them: the journal's bytes,
/// then the pointer, without the install lock.
struct LauncherRecords<'a>(&'a World);

impl ReleaseRecords for LauncherRecords<'_> {
    fn read_journal(&mut self) -> io::Result<Option<Vec<u8>>> {
        match fs::read(&self.0.journal) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn read_pointer(&mut self) -> io::Result<Option<Vec<u8>>> {
        let active = active_unit(&self.0.store_root).map_err(io::Error::other)?;
        Ok(active.map(|unit| encode_active_pointer(&unit).expect("encode the pointer")))
    }
}

fn active_unit(store_root: &Path) -> Result<Option<UnitId>, InstallPlatformError> {
    match fs::read_link(store_root.join("active")) {
        Ok(target) => {
            let name = target
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| fail("active pointer names nothing"))?;
            UnitId::new(name)
                .map(Some)
                .map_err(|source| InstallPlatformError::new(source.to_string()))
        }
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(InstallPlatformError::new(source.to_string())),
    }
}

/// What the fake machine holds.
#[derive(Debug)]
pub(super) struct World {
    pub(super) store_root: PathBuf,
    /// The update service's registration as it reads now, and the two slot
    /// files, which are durable as they are written.
    pub(super) bootstrap: Option<Bootstrap>,
    /// A bootstrap with this digest does not load.
    pub(super) broken_bootstrap: Option<String>,
    pub(super) broker: Option<Broker>,
    pub(super) firewall: Option<WindowsFirewallObservation>,
    /// The first app holds the single instance. Any other hands over to it
    /// and exits, which takes a moment.
    pub(super) apps: Vec<WindowsRunningProcess>,
    pub(super) daemons: Vec<WindowsRunningProcess>,
    pub(super) next_pid: u32,
    pub(super) clock: u64,
    /// The recorded user is signed in.
    pub(super) session: bool,
    /// The app holds the update pipe open.
    pub(super) app_reachable: bool,
    /// The app exits when it is asked to.
    pub(super) app_obeys: bool,
    /// The daemon exits when the app is asked to quit, and the app hangs.
    pub(super) app_hangs_on_quit: bool,
    /// A started release dies right after one look at it.
    pub(super) dies_after_start: bool,
    /// A copy of the app hands over and exits before the first one's daemon
    /// is ready, not after.
    pub(super) opened_daemon_is_slow: bool,
    /// How many more times somebody opens the app just before a release
    /// starts.
    pub(super) beaten_to_the_start: usize,
    /// The next release to start is gone as soon as its daemon was ready.
    pub(super) exits_once_ready: bool,
    /// The first look at what runs after a release starts fails.
    pub(super) look_after_start_fails: bool,
    pub(super) next_look_fails: bool,
    /// How many more looks the started release survives.
    pub(super) looks_left: Option<u32>,
    /// Daemons of this version never answer on their local API.
    pub(super) unhealthy_version: Option<String>,
    /// Apps of this version start, but their daemons never get ready.
    pub(super) never_ready_version: Option<String>,
    /// A broker running from this path never starts.
    pub(super) failing_broker: Option<String>,
    pub(super) failing_rule: Option<WindowsFirewallRule>,
    /// The daemon exits partway through its probation window.
    pub(super) dies_in_probation: bool,
    /// The local API stops answering partway through the window.
    pub(super) hangs_in_probation: bool,
    /// A process running this path reports another file's identity.
    pub(super) swapped_image: Option<String>,
    /// A process running the first path reports the second as its image,
    /// with the first file's identity.
    pub(super) relocated_image: Option<(String, String)>,
    /// How many deadlines were spent waiting on processes that never quit.
    pub(super) waited_out_deadlines: usize,
    pub(super) probation_windows: Vec<Duration>,
    /// The registry as the last flush left it on disk.
    pub(super) on_disk: Hive,
    /// The install journal the transaction under test writes.
    pub(super) journal: PathBuf,
    /// The journal's revision when the registry first changed after the
    /// last flush, or `None` when everything it holds is on disk.
    pub(super) unflushed_since: Option<u64>,
}

impl World {
    fn spawn(&mut self, image: String) -> WindowsRunningProcess {
        let pid = self.next_pid;
        self.next_pid += 1;
        self.clock += 1;
        WindowsRunningProcess {
            id: WindowsProcessId {
                pid,
                created: self.clock,
            },
            image,
        }
    }

    /// Start `unit`'s app and its daemon, the way a sign-in does.
    pub(super) fn launch(&mut self, unit: &UnitId) {
        let app = self.spawn(member_path(unit, WINDOWS_APP_PROGRAM));
        let daemon = self.spawn(member_path(unit, WINDOWS_DAEMON_PROGRAM));
        self.apps.push(app);
        self.daemons.push(daemon);
    }

    /// Start the app of the release the stable launcher selects now.
    pub(super) fn open_app(&mut self) {
        let unit =
            select_app_release(&mut LauncherRecords(self)).expect("the launcher selects a release");
        if self.apps.is_empty() {
            self.launch(&unit);
        } else {
            let copy = self.spawn(member_path(&unit, WINDOWS_APP_PROGRAM));
            self.apps.push(copy);
        }
    }

    fn start_broker_process(&mut self) -> Result<WindowsProcessId, InstallPlatformError> {
        let image = self
            .broker
            .as_ref()
            .ok_or_else(|| InstallPlatformError::new("no broker registered"))?
            .image
            .clone();
        if let Some(process) = self.broker.as_ref().and_then(|broker| broker.process) {
            return Ok(process);
        }
        let program = image.trim_matches('"').to_owned();
        if self.failing_broker.as_deref() == Some(program.as_str()) {
            return Err(InstallPlatformError::new("the broker stopped at once"));
        }
        let process = self.spawn(program).id;
        if let Some(broker) = &mut self.broker {
            broker.process = Some(process);
        }
        Ok(process)
    }

    /// The registry as it reads now, flushed or not.
    fn hive(&self) -> Hive {
        Hive {
            bootstrap: self
                .bootstrap
                .as_ref()
                .map(|bootstrap| (bootstrap.image, bootstrap.fallback)),
            broker: self.broker.as_ref().map(|broker| broker.image.clone()),
            firewall: self.firewall.clone(),
        }
    }

    /// The revision of the journal on disk, zero before the first one.
    fn journal_revision(&self) -> u64 {
        match fs::read(&self.journal) {
            Ok(bytes) => serde_json::from_slice::<serde_json::Value>(&bytes)
                .expect("a journal")
                .get("revision")
                .and_then(serde_json::Value::as_u64)
                .expect("a revision"),
            Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
            Err(error) => panic!("read the journal: {error}"),
        }
    }

    /// Fail the test the moment the journal has moved past a registry
    /// change that is still only in memory: a power cut now would take the
    /// change back while the journal says it happened.
    pub(super) fn assert_journal_waits_for_the_disk(&self) {
        if let Some(changed) = self.unflushed_since {
            let journal = self.journal_revision();
            assert!(
                journal <= changed,
                "the journal reached revision {journal} over a registry change made at \
                 revision {changed} that never reached the disk"
            );
        }
    }

    /// The registry changed in memory.
    fn registry_changed(&mut self) {
        self.assert_journal_waits_for_the_disk();
        if self.unflushed_since.is_none() {
            self.unflushed_since = Some(self.journal_revision());
        }
    }

    /// Write the registry to disk.
    pub(super) fn flush_hive(&mut self) {
        self.assert_journal_waits_for_the_disk();
        self.on_disk = self.hive();
        self.unflushed_since = None;
    }

    /// Lose power: every registry change since the last flush is gone,
    /// every process dies, nobody is signed in, and the service control
    /// manager starts the broker from whatever its image names on disk.
    pub(super) fn reboot(&mut self) {
        self.assert_journal_waits_for_the_disk();
        self.unflushed_since = None;
        let Hive {
            bootstrap,
            broker,
            firewall,
        } = self.on_disk.clone();
        match (&mut self.bootstrap, bootstrap) {
            (Some(live), Some((image, fallback))) => {
                live.image = image;
                live.fallback = fallback;
            }
            (live, on_disk) => assert_eq!(
                live.is_some(),
                on_disk.is_some(),
                "no transaction registers or removes the update service"
            ),
        }
        self.broker = broker.map(|image| Broker {
            image,
            process: None,
        });
        self.firewall = firewall;
        self.apps.clear();
        self.daemons.clear();
        self.session = false;
        if self.broker.is_some() {
            drop(self.start_broker_process());
        }
    }

    fn version_of(unit_image: &str) -> Result<&'static str, InstallPlatformError> {
        if unit_image.contains(&"a".repeat(64)) {
            Ok(PRIOR_VERSION)
        } else if unit_image.contains(&"b".repeat(64)) {
            Ok(CANDIDATE_VERSION)
        } else {
            Err(InstallPlatformError::new("not a known unit's image"))
        }
    }

    fn find(&self, id: WindowsProcessId) -> Option<&WindowsRunningProcess> {
        self.apps
            .iter()
            .chain(&self.daemons)
            .find(|process| process.id == id)
    }

    fn is_broker(&self, id: WindowsProcessId) -> bool {
        self.broker
            .as_ref()
            .is_some_and(|broker| broker.process == Some(id))
    }

    /// One of `processes` that is a second copy of the app, which has now
    /// handed over and exited.
    fn end_a_second_copy(&mut self, processes: &[WindowsProcessId]) -> Option<WindowsProcessId> {
        let copy = self
            .apps
            .iter()
            .skip(1)
            .position(|app| processes.contains(&app.id))?;
        Some(self.apps.remove(copy + 1).id)
    }

    pub(super) fn end(&mut self, processes: &[WindowsProcessId]) {
        self.apps.retain(|app| !processes.contains(&app.id));
        self.daemons
            .retain(|daemon| !processes.contains(&daemon.id));
    }
}

pub(super) type SharedWorld = Arc<Mutex<World>>;

fn fail(detail: &str) -> InstallPlatformError {
    InstallPlatformError::new(detail)
}

pub(super) struct FakeExecutor {
    pub(super) world: SharedWorld,
    pub(super) boundaries: SharedBoundaries,
}

/// The update service's registration, driven by the real replacement order
/// with a crash boundary at each durable step.
struct FakeUpdateService<'a> {
    world: &'a SharedWorld,
    boundaries: &'a SharedBoundaries,
}

impl FakeUpdateService<'_> {
    /// One change, to the registry or, for a slot, to a file.
    fn change(
        &mut self,
        label: &str,
        in_registry: bool,
        change: impl FnOnce(&mut Bootstrap),
    ) -> io::Result<()> {
        boundary(self.boundaries, &format!("{label}:before"));
        {
            let mut world = lock(self.world);
            let bootstrap = world
                .bootstrap
                .as_mut()
                .ok_or_else(|| io::Error::other("no update service registered"))?;
            change(bootstrap);
            if in_registry {
                world.registry_changed();
            }
        }
        boundary(self.boundaries, &format!("{label}:after"));
        Ok(())
    }
}

impl UpdateServiceConfig for FakeUpdateService<'_> {
    fn set_image(&mut self, slot: BootstrapSlot) -> io::Result<()> {
        self.change("bootstrap-image", true, |bootstrap| bootstrap.image = slot)
    }

    fn set_fallback(&mut self, slot: BootstrapSlot) -> io::Result<()> {
        self.change("bootstrap-fallback", true, |bootstrap| {
            bootstrap.fallback = slot;
        })
    }

    fn write_slot(&mut self, slot: BootstrapSlot, source: &Path) -> io::Result<()> {
        let digest = identity_of(source.to_str().expect("UTF-8 source")).sha256;
        self.change("bootstrap-write", false, |bootstrap| match slot {
            BootstrapSlot::A => bootstrap.slot_a = digest,
            BootstrapSlot::B => bootstrap.slot_b = digest,
        })
    }

    fn probe_slot(&mut self, slot: BootstrapSlot) -> io::Result<()> {
        let world = lock(self.world);
        let held = world
            .bootstrap
            .as_ref()
            .map(|bootstrap| bootstrap.held(slot));
        if held.is_some() && held == world.broken_bootstrap.as_deref() {
            return Err(io::Error::other("the bootstrap did not load"));
        }
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        flush(self.world, self.boundaries);
        Ok(())
    }

    fn start(&mut self) -> io::Result<()> {
        panic!("a transaction never starts the update service");
    }
}

/// Write the registry to disk, and record where it happened.
fn flush(world: &SharedWorld, boundaries: &SharedBoundaries) {
    lock(world).flush_hive();
    let mut boundaries = lock(boundaries);
    let passed = boundaries.passed;
    boundaries.flushes.push(passed);
}

fn service_failure(source: &io::Error) -> InstallPlatformError {
    InstallPlatformError::new(source.to_string())
}

impl WindowsInstallExecutor for FakeExecutor {
    fn active_unit(&mut self) -> Result<Option<UnitId>, InstallPlatformError> {
        active_unit(&lock(&self.world).store_root)
    }

    fn bind_unit(&mut self, unit: &UnitRecord) -> Result<WindowsUnitBinding, InstallPlatformError> {
        let version = World::version_of(unit.id().as_str())?;
        let identity = |member| identity_of(&member_path(unit.id(), member));
        Ok(WindowsUnitBinding {
            unit: unit.id().clone(),
            version: version.to_owned(),
            app: identity(WINDOWS_APP_PROGRAM),
            daemon: identity(WINDOWS_DAEMON_PROGRAM),
            broker: identity(WINDOWS_BROKER_PROGRAM),
            bootstrap: identity(WINDOWS_BOOTSTRAP_PROGRAM),
        })
    }

    fn observe_bootstrap(&mut self) -> Result<Option<BootstrapSlot>, InstallPlatformError> {
        Ok(lock(&self.world)
            .bootstrap
            .as_ref()
            .map(|bootstrap| bootstrap.image))
    }

    fn bootstrap_sha256(&mut self, slot: BootstrapSlot) -> Result<String, InstallPlatformError> {
        lock(&self.world)
            .bootstrap
            .as_ref()
            .map(|bootstrap| bootstrap.held(slot).to_owned())
            .ok_or_else(|| fail("no update service registered"))
    }

    fn install_bootstrap(
        &mut self,
        proven: BootstrapSlot,
        source: &str,
    ) -> Result<(), InstallPlatformError> {
        let mut service = FakeUpdateService {
            world: &self.world,
            boundaries: &self.boundaries,
        };
        install_bootstrap(&mut service, proven, Path::new(source))
            .map_err(|source| service_failure(&source))
    }

    fn restore_bootstrap(&mut self, proven: BootstrapSlot) -> Result<(), InstallPlatformError> {
        let mut service = FakeUpdateService {
            world: &self.world,
            boundaries: &self.boundaries,
        };
        restore_bootstrap(&mut service, proven).map_err(|source| service_failure(&source))
    }

    fn observe_broker(&mut self) -> Result<Option<WindowsBrokerObservation>, InstallPlatformError> {
        Ok(lock(&self.world)
            .broker
            .as_ref()
            .map(|broker| WindowsBrokerObservation {
                image: broker.image.clone(),
                running: broker.process.is_some(),
            }))
    }

    fn switch_broker(&mut self, program: &str) -> Result<(), InstallPlatformError> {
        boundary(&self.boundaries, "broker-stop:before");
        {
            let mut world = lock(&self.world);
            let broker = world
                .broker
                .as_mut()
                .ok_or_else(|| fail("no broker registered"))?;
            broker.process = None;
        }
        boundary(&self.boundaries, "broker-stop:after");
        {
            let mut world = lock(&self.world);
            let broker = world
                .broker
                .as_mut()
                .ok_or_else(|| fail("no broker registered"))?;
            broker.image = format!("\"{program}\"");
            world.registry_changed();
        }
        boundary(&self.boundaries, "broker-switch:after");
        Ok(())
    }

    fn start_broker(&mut self) -> Result<WindowsProcessId, InstallPlatformError> {
        boundary(&self.boundaries, "broker-start:before");
        let process = lock(&self.world).start_broker_process()?;
        boundary(&self.boundaries, "broker-start:after");
        Ok(process)
    }

    fn observe_firewall(
        &mut self,
    ) -> Result<Option<WindowsFirewallObservation>, InstallPlatformError> {
        Ok(lock(&self.world).firewall.clone())
    }

    fn set_firewall_rule(
        &mut self,
        rule: WindowsFirewallRule,
        program: Option<&str>,
    ) -> Result<(), InstallPlatformError> {
        boundary(&self.boundaries, "firewall:before");
        {
            let mut world = lock(&self.world);
            if world.failing_rule == Some(rule) {
                return Err(fail("the firewall refused"));
            }
            let firewall = world
                .firewall
                .as_mut()
                .ok_or_else(|| fail("no firewall is running"))?;
            let held = match rule {
                WindowsFirewallRule::Daemon => &mut firewall.daemon,
                WindowsFirewallRule::App => &mut firewall.app,
            };
            *held = program.map(str::to_owned);
            world.registry_changed();
        }
        boundary(&self.boundaries, "firewall:after");
        Ok(())
    }

    fn flush_registry(&mut self) -> Result<(), InstallPlatformError> {
        flush(&self.world, &self.boundaries);
        Ok(())
    }

    fn observe_runtime(&mut self) -> Result<WindowsRuntimeObservation, InstallPlatformError> {
        moment(&self.boundaries);
        let mut world = lock(&self.world);
        if std::mem::take(&mut world.next_look_fails) {
            return Err(fail("the process list could not be read"));
        }
        match world.looks_left {
            Some(0) => {
                world.apps.clear();
                world.daemons.clear();
                world.looks_left = None;
            }
            Some(looks) => world.looks_left = Some(looks - 1),
            None => {}
        }
        Ok(WindowsRuntimeObservation {
            apps: world.apps.clone(),
            daemons: world.daemons.clone(),
        })
    }

    fn process_image(
        &mut self,
        process: WindowsProcessId,
    ) -> Result<Option<WindowsProcessImage>, InstallPlatformError> {
        let world = lock(&self.world);
        let path = if world.is_broker(process) {
            world
                .broker
                .as_ref()
                .map(|broker| broker.image.trim_matches('"').to_owned())
        } else {
            world.find(process).map(|running| running.image.clone())
        };
        Ok(path.map(|path| {
            let identity = if world.swapped_image.as_deref() == Some(path.as_str()) {
                identity_of("another file altogether")
            } else {
                identity_of(&path)
            };
            let path = match &world.relocated_image {
                Some((from, to)) if *from == path => to.clone(),
                _ => path,
            };
            WindowsProcessImage { path, identity }
        }))
    }

    fn wait_for_every_exit(
        &mut self,
        processes: &[WindowsProcessId],
        _timeout: Duration,
    ) -> Result<bool, InstallPlatformError> {
        let mut world = lock(&self.world);
        let exited = processes.iter().all(|id| world.find(*id).is_none());
        if !exited {
            world.waited_out_deadlines += 1;
        }
        Ok(exited)
    }

    fn wait_for_any_exit(
        &mut self,
        processes: &[WindowsProcessId],
        timeout: Duration,
    ) -> Result<Option<WindowsProcessId>, InstallPlatformError> {
        if let Some(copy) = lock(&self.world).end_a_second_copy(processes) {
            return Ok(Some(copy));
        }
        boundary(&self.boundaries, "probation");
        let mut world = lock(&self.world);
        world.probation_windows.push(timeout);
        if world.dies_in_probation {
            let daemons: Vec<_> = world.daemons.iter().map(|daemon| daemon.id).collect();
            world.end(&daemons);
        }
        if world.hangs_in_probation {
            world.unhealthy_version = Some(CANDIDATE_VERSION.to_owned());
        }
        Ok(processes
            .iter()
            .find(|id| world.find(**id).is_none())
            .copied())
    }

    fn terminate(&mut self, processes: &[WindowsProcessId]) -> Result<(), InstallPlatformError> {
        boundary(&self.boundaries, "terminate:before");
        lock(&self.world).end(processes);
        boundary(&self.boundaries, "terminate:after");
        Ok(())
    }

    fn wait_for_daemon(
        &mut self,
        app: WindowsProcessId,
        _timeout: Duration,
    ) -> Result<(), InstallPlatformError> {
        let world = lock(&self.world);
        if world.opened_daemon_is_slow && world.find(app).is_none() {
            return Err(fail("the app exited before its daemon was ready"));
        }
        let daemon = world
            .daemons
            .first()
            .ok_or_else(|| fail("the app exited before its daemon was ready"))?;
        if world.never_ready_version.as_deref() == Some(World::version_of(&daemon.image)?) {
            return Err(fail("the daemon was not ready in time"));
        }
        Ok(())
    }

    fn http_get(
        &mut self,
        path: &str,
        _max_bytes: usize,
    ) -> Result<LocalHttpResponse, InstallPlatformError> {
        boundary(&self.boundaries, "http");
        let world = lock(&self.world);
        let daemon = world
            .daemons
            .first()
            .ok_or_else(|| fail("nothing answers on the local API"))?;
        let version = World::version_of(&daemon.image)?;
        if world.unhealthy_version.as_deref() == Some(version) {
            return Err(fail("the local API does not answer"));
        }
        let body = match path {
            "/health" => serde_json::json!({"status": "healthy", "version": version}),
            "/api/v1/system" => serde_json::json!({"data": {"identity": {
                "version": version,
                "instance_id": "instance",
                "instance_name": "lights",
            }}}),
            other => panic!("unexpected proof request {other}"),
        };
        Ok(LocalHttpResponse {
            status: 200,
            body: serde_json::to_vec(&body).expect("encode a proof response"),
        })
    }
}

pub(super) struct FakeSession {
    pub(super) world: SharedWorld,
    pub(super) boundaries: SharedBoundaries,
}

impl WindowsSessionHost for FakeSession {
    fn ask_app_to_quit(&mut self) -> bool {
        boundary(&self.boundaries, "quit:before");
        let reachable = {
            let mut world = lock(&self.world);
            if world.app_reachable && world.app_hangs_on_quit {
                world.daemons.clear();
            } else if world.app_reachable && world.app_obeys {
                world.apps.clear();
                world.daemons.clear();
            }
            world.app_reachable
        };
        boundary(&self.boundaries, "quit:after");
        reachable
    }

    fn start_app(
        &mut self,
        app: &str,
        arguments: &[&str],
    ) -> Result<WindowsAppStart, InstallPlatformError> {
        assert_eq!(arguments, ["--minimized"]);
        boundary(&self.boundaries, "start:before");
        let started = {
            let mut world = lock(&self.world);
            if !world.session {
                return Ok(WindowsAppStart::NoSession);
            }
            let unit = app
                .strip_prefix(UNITS_ROOT)
                .and_then(|rest| rest.strip_prefix('\\'))
                .and_then(|rest| rest.split('\\').next())
                .ok_or_else(|| fail("the app is not in a unit"))?;
            let unit = UnitId::new(unit)
                .map_err(|source| InstallPlatformError::new(source.to_string()))?;
            if world.beaten_to_the_start > 0 {
                world.beaten_to_the_start -= 1;
                world.open_app();
            }
            if !world.apps.is_empty() {
                // Hands over to the app that runs, and is gone.
                let copy = world.spawn(app.to_owned());
                return Ok(WindowsAppStart::Started(copy));
            }
            world.launch(&unit);
            world.next_look_fails = std::mem::take(&mut world.look_after_start_fails);
            if std::mem::take(&mut world.exits_once_ready) {
                world.looks_left = Some(0);
            }
            if world.dies_after_start {
                world.looks_left = Some(1);
            }
            world.apps[0].clone()
        };
        boundary(&self.boundaries, "start:after");
        Ok(WindowsAppStart::Started(started))
    }
}

/// A real store holding two real unit directories, the prior active.
///
/// The store's lock is taken once and every transaction shares it, the way
/// one activator process holds it.
pub(super) struct Fixture {
    _root: tempfile::TempDir,
    pub(super) store: InstallStore,
    lock: RefCell<InstallLock>,
    pub(super) prior: UnitRecord,
    pub(super) candidate: UnitRecord,
}

fn unit_record(store: &InstallStore, seed: char) -> UnitRecord {
    let id = UnitId::new(seed.to_string().repeat(64)).expect("unit id");
    let path = store.root().join("units").join(id.as_str());
    fs::create_dir_all(&path).expect("unit directory");
    let directory = ReadOnlyDirectoryAuthority::open(&path).expect("open unit");
    UnitRecord::new(id, path, directory).expect("unit record")
}

impl Fixture {
    pub(super) fn new() -> Self {
        let root = tempfile::tempdir().expect("fixture root");
        let store = InstallStore::new(root.path().join("releases"), 64 * 1024);
        let lock = store.acquire_lock().expect("fixture lock");
        let prior = unit_record(&store, 'a');
        let candidate = unit_record(&store, 'b');
        store
            .set_active(Some(prior.id()), &lock)
            .expect("activate the prior");
        Self {
            _root: root,
            store,
            lock: RefCell::new(lock),
            prior,
            candidate,
        }
    }

    /// Run `body` under the fixture's store lock.
    pub(super) fn with_lock<R>(&self, body: impl FnOnce(&mut InstallLock) -> R) -> R {
        body(&mut self.lock.borrow_mut())
    }

    pub(super) fn active_unit(&self) -> Option<UnitId> {
        self.with_lock(|lock| self.store.active_unit(lock).expect("active unit"))
    }

    pub(super) fn journal(&self) -> Option<crate::InstallJournalV1> {
        self.with_lock(|lock| self.store.load_journal(lock).expect("load journal"))
    }

    pub(super) fn deactivate(&self) {
        self.with_lock(|lock| self.store.set_active(None, lock).expect("deactivate"));
    }
}
