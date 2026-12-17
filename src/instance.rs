//! One normal process owns the session. Other launches leave durable, private
//! requests and never initialize AppKit, PDFium, the updater or credentials.
use super::{Context, Path, PathBuf, Result};

#[cfg(unix)]
mod native {
    use super::*;
    use serde::{Deserialize, Serialize};
    use std::{
        fs,
        io::{Read, Write},
        os::{
            fd::AsRawFd,
            unix::{
                ffi::{OsStrExt, OsStringExt},
                fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
                net::{UnixListener, UnixStream},
            },
        },
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc, Mutex,
        },
        thread::{self, JoinHandle},
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    const MAGIC: &[u8; 8] = b"STPDFI01";
    const MAX_PATH: usize = 16_384;
    const MAX_QUEUE: usize = 256;
    const LOCK_EX_NB: i32 = 2 | 4;
    #[cfg(target_os = "macos")]
    const NOFOLLOW: i32 = 0x100;
    #[cfg(not(target_os = "macos"))]
    const NOFOLLOW: i32 = 0x20000;

    unsafe extern "C" {
        fn flock(fd: i32, operation: i32) -> i32;
        fn geteuid() -> u32;
    }

    #[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    struct Image {
        dev: u64,
        ino: u64,
    }
    fn image(path: &Path) -> Result<Image> {
        let m = fs::metadata(path)?;
        Ok(Image {
            dev: m.dev(),
            ino: m.ino(),
        })
    }
    #[derive(Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Closing {
        schema: u8,
        pid: u32,
        update: bool,
        created: u64,
        executable: PathBuf,
        image: Image,
    }

    fn now() -> Result<u64> {
        Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
    }
    fn check(path: &Path, directory: bool) -> Result<fs::Metadata> {
        let m = fs::symlink_metadata(path)?;
        let kind = m.file_type();
        // SAFETY: geteuid has no arguments or side effects.
        if kind.is_symlink()
            || (directory && !kind.is_dir())
            || (!directory && !kind.is_file())
            || m.uid() != unsafe { geteuid() }
            || m.mode() & 0o777 != if directory { 0o700 } else { 0o600 }
            || (!directory && m.nlink() != 1)
        {
            return Err("Percorso dell’istanza non privato: richiesti proprietario corrente, cartelle 0700 e file 0600 senza collegamenti.".into());
        }
        Ok(m)
    }
    fn directory(path: &Path) -> Result<()> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)?;
        check(path, true)?;
        Ok(())
    }
    fn sync_dir(path: &Path) -> Result<()> {
        fs::File::open(path)?.sync_all()?;
        Ok(())
    }
    fn open(path: &Path, create_new: bool) -> Result<fs::File> {
        let mut options = fs::OpenOptions::new();
        options
            .read(true)
            .write(true)
            .mode(0o600)
            .custom_flags(NOFOLLOW);
        if create_new {
            options.create_new(true);
        } else {
            options.create(true);
        }
        let f = options.open(path)?;
        let m = check(path, false)?;
        let actual = f.metadata()?;
        if m.dev() != actual.dev() || m.ino() != actual.ino() {
            return Err("Il percorso dell’istanza è cambiato durante l’apertura.".into());
        }
        Ok(f)
    }
    fn read(path: &Path, limit: u64) -> Result<Vec<u8>> {
        let m = check(path, false)?;
        if m.len() > limit {
            return Err("Richiesta dell’istanza troppo grande.".into());
        }
        let mut file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(NOFOLLOW)
            .open(path)?;
        let actual = file.metadata()?;
        if m.dev() != actual.dev() || m.ino() != actual.ino() {
            return Err("Richiesta dell’istanza sostituita durante la lettura.".into());
        }
        let mut bytes = Vec::new();
        Read::by_ref(&mut file)
            .take(limit + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 != m.len() || bytes.len() as u64 > limit {
            return Err("Dimensione della richiesta non valida.".into());
        }
        Ok(bytes)
    }
    fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
        let parent = path.parent().ok_or("Cartella dell’istanza assente.")?;
        let temporary = parent.join(format!(".pending-{}", nonce()?));
        let result = (|| -> Result<()> {
            let mut file = open(&temporary, true)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            fs::rename(&temporary, path)?;
            sync_dir(parent)
        })();
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }
    fn nonce() -> Result<String> {
        let mut bytes = [0u8; 16];
        fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
    }
    fn valid_request(name: &str) -> bool {
        name.strip_prefix("request-")
            .and_then(|s| s.strip_suffix(".bin"))
            .is_some_and(|s| {
                let bytes = s.as_bytes();
                bytes.len() == 65
                    && bytes[32] == b'-'
                    && bytes[..32]
                        .iter()
                        .chain(bytes[33..].iter())
                        .all(|b| b.is_ascii_hexdigit())
            })
    }
    fn queued(inbox: &Path) -> Result<Vec<String>> {
        check(inbox, true)?;
        let mut names = Vec::new();
        for entry in fs::read_dir(inbox)? {
            let entry = entry?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                return Err("Nome della richiesta non valido.".into());
            };
            if name.starts_with(".pending-") {
                continue;
            }
            if !valid_request(&name) {
                return Err("File inatteso nella coda privata dell’istanza.".into());
            }
            names.push(name);
            if names.len() > MAX_QUEUE {
                return Err("Troppe richieste nella coda privata.".into());
            }
        }
        names.sort();
        Ok(names)
    }
    fn encode(path: Option<&Path>) -> Result<Vec<u8>> {
        let raw = path.map_or(&[][..], |p| p.as_os_str().as_bytes());
        if raw.len() > MAX_PATH || raw.contains(&0) || path.is_some_and(|p| !p.is_absolute()) {
            return Err("Percorso da inoltrare non valido o troppo lungo.".into());
        }
        let mut bytes = MAGIC.to_vec();
        bytes.extend_from_slice(&(raw.len() as u32).to_be_bytes());
        bytes.extend_from_slice(raw);
        Ok(bytes)
    }
    fn decode(bytes: &[u8]) -> Result<Option<PathBuf>> {
        if bytes.len() < 12 || &bytes[..8] != MAGIC {
            return Err("Protocollo della richiesta non valido.".into());
        }
        let len = u32::from_be_bytes(bytes[8..12].try_into()?) as usize;
        if len > MAX_PATH || bytes.len() != 12 + len || bytes[12..].contains(&0) {
            return Err("Dimensione o contenuto della richiesta non valido.".into());
        }
        if len == 0 {
            return Ok(None);
        }
        let path = PathBuf::from(std::ffi::OsString::from_vec(bytes[12..].to_vec()));
        if !path.is_absolute() {
            return Err("La richiesta deve contenere un percorso assoluto.".into());
        }
        Ok(Some(path))
    }
    fn normalized(path: PathBuf) -> Result<PathBuf> {
        let path = if path.is_absolute() {
            path
        } else {
            std::env::current_dir()?.join(path)
        };
        let mut result = PathBuf::new();
        for component in path.components() {
            use std::path::Component;
            match component {
                Component::ParentDir => {
                    result.pop();
                }
                Component::CurDir => {}
                other => result.push(other.as_os_str()),
            }
        }
        encode(Some(&result))?;
        Ok(result)
    }
    fn lock_queue(inbox: &Path) -> Result<fs::File> {
        let queue_lock = open(
            &inbox
                .parent()
                .ok_or("Cartella della coda assente.")?
                .join("queue.lock"),
            false,
        )?;
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            // SAFETY: private retained file descriptor; bounded nonblocking lock.
            if unsafe { flock(queue_lock.as_raw_fd(), LOCK_EX_NB) } == 0 {
                break;
            }
            let error = std::io::Error::last_os_error();
            if error.kind() != std::io::ErrorKind::WouldBlock || Instant::now() >= deadline {
                return Err(error.into());
            }
            thread::sleep(Duration::from_millis(10));
        }
        Ok(queue_lock)
    }
    fn spool(inbox: &Path, paths: &[PathBuf], activate: bool) -> Result<()> {
        let _queue_lock = lock_queue(inbox)?;
        if paths.len() > MAX_QUEUE
            || queued(inbox)?.len() + paths.len().max(usize::from(activate)) > MAX_QUEUE
        {
            return Err("Troppe richieste di apertura; l’istanza esistente è conservata.".into());
        }
        let payloads = if paths.is_empty() && activate {
            vec![encode(None)?]
        } else {
            paths
                .iter()
                .map(|p| encode(Some(p)))
                .collect::<Result<Vec<_>>>()?
        };
        for payload in payloads {
            let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
            let name = format!("request-{stamp:032x}-{}.bin", nonce()?);
            atomic(&inbox.join(name), &payload)?;
        }
        Ok(())
    }
    fn closing(path: &Path) -> Result<Option<Closing>> {
        if !path.try_exists()? {
            return Ok(None);
        }
        let value: Closing = serde_json::from_slice(&read(path, 8192)?)?;
        if value.schema != 1
            || !value.executable.is_absolute()
            || value.created > now()?.saturating_add(5)
        {
            return Err("Indicatore di chiusura dell’istanza non valido.".into());
        }
        Ok(Some(value))
    }
    fn socket_check(path: &Path) -> Result<()> {
        use std::os::unix::fs::FileTypeExt;
        let m = fs::symlink_metadata(path)?;
        // SAFETY: geteuid has no arguments or side effects.
        if !m.file_type().is_socket()
            || m.uid() != unsafe { geteuid() }
            || m.mode() & 0o777 != 0o600
        {
            return Err("Canale dell’istanza non privato.".into());
        }
        Ok(())
    }
    fn signal(path: &Path) -> Result<()> {
        if !path.try_exists()? {
            return Ok(());
        }
        socket_check(path)?;
        if let Ok(mut stream) = UnixStream::connect(path) {
            stream.set_write_timeout(Some(Duration::from_millis(100)))?;
            let _ = stream.write_all(MAGIC);
        }
        Ok(())
    }

    pub(crate) struct Request {
        pub(crate) id: String,
        pub(crate) path: Option<PathBuf>,
    }
    pub(crate) struct Service {
        _lock: fs::File,
        directory: PathBuf,
        inbox: PathBuf,
        socket: Option<PathBuf>,
        executable: PathBuf,
        image: Image,
        context: Arc<Mutex<Option<Context>>>,
        focus: Arc<AtomicBool>,
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }
    impl Service {
        fn new(
            lock: fs::File,
            directory: PathBuf,
            executable: PathBuf,
            image: Image,
        ) -> Result<Self> {
            let inbox = directory.join("inbox");
            let socket = directory.join("wake.sock");
            let (listener, socket) = if socket.as_os_str().as_bytes().len() < 100 {
                if socket.try_exists()? {
                    socket_check(&socket)?;
                    fs::remove_file(&socket)?;
                }
                let listener = UnixListener::bind(&socket)?;
                fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
                listener.set_nonblocking(true)?;
                (Some(listener), Some(socket))
            } else {
                (None, None)
            };
            let context: Arc<Mutex<Option<Context>>> = Arc::new(Mutex::new(None));
            let focus = Arc::new(AtomicBool::new(false));
            let stop = Arc::new(AtomicBool::new(false));
            let (c, f, s, q) = (context.clone(), focus.clone(), stop.clone(), inbox.clone());
            let thread = thread::spawn(move || {
                let mut previous = Vec::new();
                while !s.load(Ordering::Acquire) {
                    let mut signalled = false;
                    if let Some(listener) = &listener {
                        for _ in 0..8 {
                            let Ok((mut stream, _)) = listener.accept() else {
                                break;
                            };
                            let _ = stream.set_read_timeout(Some(Duration::from_millis(40)));
                            let mut magic = [0; 8];
                            if stream.read_exact(&mut magic).is_ok() && &magic == MAGIC {
                                signalled = true;
                            }
                        }
                    }
                    let current = queued(&q).unwrap_or_default();
                    if signalled || current != previous {
                        f.store(true, Ordering::Release);
                    }
                    if signalled || !current.is_empty() {
                        if let Ok(context) = c.lock() {
                            if let Some(context) = context.as_ref() {
                                context.request_repaint();
                            }
                        }
                    }
                    previous = current;
                    thread::sleep(Duration::from_millis(150));
                }
            });
            Ok(Self {
                _lock: lock,
                directory,
                inbox,
                socket,
                executable,
                image,
                context,
                focus,
                stop,
                thread: Some(thread),
            })
        }
        pub(crate) fn bind_context(&self, context: &Context) {
            if let Ok(mut slot) = self.context.lock() {
                *slot = Some(context.clone());
            }
        }
        pub(crate) fn take_focus(&self) -> bool {
            self.focus.swap(false, Ordering::AcqRel)
        }
        pub(crate) fn peek(&self) -> Result<Option<Request>> {
            let Some(id) = queued(&self.inbox)?.into_iter().next() else {
                return Ok(None);
            };
            let path = decode(&read(&self.inbox.join(&id), (MAX_PATH + 12) as u64)?)?;
            Ok(Some(Request { id, path }))
        }
        pub(crate) fn acknowledge(&self, request: &Request) -> Result<()> {
            if !valid_request(&request.id) {
                return Err("Identificatore della richiesta non valido.".into());
            }
            let path = self.inbox.join(&request.id);
            if decode(&read(&path, (MAX_PATH + 12) as u64)?)? != request.path {
                return Err("La richiesta è cambiata prima della conferma.".into());
            }
            fs::remove_file(path)?;
            sync_dir(&self.inbox)
        }
        pub(crate) fn mark_closing(&self, update: bool) -> Result<()> {
            // Serialize the last close decision with producers. Normal Quit
            // must accept earlier requests first. Updates preserve the inbox
            // for their successor, including requests blocked by a live draft.
            let _queue_lock = lock_queue(&self.inbox)?;
            if !update && !queued(&self.inbox)?.is_empty() {
                return Err("Un’apertura è in attesa: completa l’operazione corrente prima di chiudere l’app.".into());
            }
            atomic(
                &self.directory.join("closing.json"),
                &serde_json::to_vec(&Closing {
                    schema: 1,
                    pid: std::process::id(),
                    update,
                    created: now()?,
                    executable: self.executable.clone(),
                    image: self.image,
                })?,
            )
        }
        pub(crate) fn cancel_closing(&self) -> Result<()> {
            let path = self.directory.join("closing.json");
            if let Some(marker) = closing(&path)? {
                if marker.pid != std::process::id() {
                    return Err("L’indicatore appartiene a un’altra istanza.".into());
                }
                fs::remove_file(path)?;
                sync_dir(&self.directory)?;
            }
            Ok(())
        }
    }
    impl Drop for Service {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
            if let Some(socket) = &self.socket {
                if socket_check(socket).is_ok() {
                    let _ = fs::remove_file(socket);
                }
            }
            // _lock is released last, after listener teardown. Never remove inbox
            // requests or the closing marker; the next owner adopts both.
        }
    }
    pub(crate) enum Claim {
        Primary(Service),
        Forwarded,
        Relaunch(PathBuf),
    }
    pub(crate) fn claim(paths: Vec<PathBuf>) -> Result<Claim> {
        let home = std::env::var_os("HOME").ok_or("Cartella utente non disponibile.")?;
        let directory = PathBuf::from(home).join("Library/Application Support/Studio PDF/Instance");
        claim_at(directory, paths)
    }
    pub(crate) fn claim_at(directory_path: PathBuf, paths: Vec<PathBuf>) -> Result<Claim> {
        claim_with_timeout(directory_path, paths, Duration::from_secs(20))
    }
    fn claim_with_timeout(
        directory_path: PathBuf,
        paths: Vec<PathBuf>,
        timeout: Duration,
    ) -> Result<Claim> {
        directory(&directory_path)?;
        let inbox = directory_path.join("inbox");
        directory(&inbox)?;
        let paths = paths
            .into_iter()
            .map(normalized)
            .collect::<Result<Vec<_>>>()?;
        let executable = std::env::current_exe()?;
        let initial_image = image(&executable)?;
        let deadline = Instant::now() + timeout;
        let mut spooled = false;
        loop {
            let lock = open(&directory_path.join("instance.lock"), false)?;
            // SAFETY: lock is a retained regular private file. LOCK_EX|LOCK_NB.
            let owned = unsafe { flock(lock.as_raw_fd(), LOCK_EX_NB) } == 0;
            if !owned {
                let error = std::io::Error::last_os_error();
                if error.kind() != std::io::ErrorKind::WouldBlock {
                    return Err(error.into());
                }
            }
            let marker = closing(&directory_path.join("closing.json"))?;
            if owned {
                // A process loaded before an update must not beat Sparkle's new
                // executable to the lock and then consume its session checkpoint.
                if marker.as_ref().is_some_and(|m| {
                    m.update
                        && m.image == initial_image
                        && now().is_ok_and(|n| n.saturating_sub(m.created) < 30)
                }) {
                    if !spooled {
                        spool(&inbox, &paths, false)?;
                        spooled = true;
                    }
                    drop(lock);
                    if image(&executable)? != initial_image {
                        return Ok(Claim::Relaunch(executable));
                    }
                    if Instant::now() >= deadline {
                        return Err("L’aggiornamento non ha ancora sostituito l’app. Le richieste restano conservate; riprova tra qualche secondo.".into());
                    }
                    thread::sleep(Duration::from_millis(100));
                    continue;
                }
                if !spooled {
                    spool(&inbox, &paths, false)?;
                }
                if marker.is_some() {
                    fs::remove_file(directory_path.join("closing.json"))?;
                    sync_dir(&directory_path)?;
                }
                return Ok(Claim::Primary(Service::new(
                    lock,
                    directory_path,
                    executable,
                    initial_image,
                )?));
            }
            if !spooled {
                spool(&inbox, &paths, true)?;
                spooled = true;
            }
            // A close can have started while this launch was spooling. The
            // closing owner checks the same queue lock before approving Quit.
            let marker = closing(&directory_path.join("closing.json"))?;
            if marker.is_none() {
                signal(&directory_path.join("wake.sock"))?;
                return Ok(Claim::Forwarded);
            }
            drop(lock);
            if Instant::now() >= deadline {
                return Err("L’altra istanza sta ancora terminando. Le richieste restano conservate; riprova tra qualche secondo.".into());
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::process::Command;

        struct Fixture(PathBuf);
        impl Fixture {
            fn new() -> Result<Self> {
                let path = std::env::temp_dir().join(format!("studio-instance-{}", nonce()?));
                directory(&path)?;
                Ok(Self(path))
            }
        }
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        fn primary(directory: &Path) -> Result<Service> {
            match claim_at(directory.to_owned(), Vec::new())? {
                Claim::Primary(owner) => Ok(owner),
                _ => Err("Owner expected".into()),
            }
        }
        fn worker(directory: &Path, paths: &[PathBuf]) -> Result<Command> {
            let mut command = Command::new(std::env::current_exe()?);
            command
                .args([
                    "--exact",
                    "instance::native::tests::child_claim_worker",
                    "--nocapture",
                ])
                .env("STUDIO_INSTANCE_WORKER", directory)
                .env("STUDIO_INSTANCE_PATHS", serde_json::to_string(paths)?);
            Ok(command)
        }

        #[test]
        fn child_claim_worker() -> Result<()> {
            let Some(directory) = std::env::var_os("STUDIO_INSTANCE_WORKER") else {
                return Ok(());
            };
            let paths = serde_json::from_str(&std::env::var("STUDIO_INSTANCE_PATHS")?)?;
            match claim_at(PathBuf::from(directory), paths)? {
                Claim::Primary(owner) => {
                    println!("instance-role:primary");
                    thread::sleep(Duration::from_millis(100));
                    drop(owner);
                }
                Claim::Forwarded => println!("instance-role:forwarded"),
                Claim::Relaunch(_) => println!("instance-role:relaunch"),
            }
            Ok(())
        }

        #[test]
        fn second_process_forwards_exact_paths_without_claiming_session() -> Result<()> {
            let fixture = Fixture::new()?;
            let owner = primary(&fixture.0)?;
            let paths = vec![
                fixture.0.join("Città 100%.pdf"),
                fixture.0.join("secondo.pdf"),
            ];
            let output = worker(&fixture.0, &paths)?.output()?;
            assert!(output.status.success());
            assert!(String::from_utf8_lossy(&output.stdout).contains("instance-role:forwarded"));
            for expected in paths {
                let request = owner.peek()?.ok_or("Forwarded path missing")?;
                assert_eq!(request.path.as_ref(), Some(&expected));
                owner.acknowledge(&request)?;
            }
            assert!(owner.peek()?.is_none());
            Ok(())
        }

        #[test]
        #[ignore = "richiede PDFIUM_LIB"]
        fn finder_handoff_acknowledges_only_after_open_and_replays_once() -> Result<()> {
            use crate::{library, session, Engine, Studio};
            let dir = Fixture::new()?;
            let file = dir.0.join("Scansione con spazi.pdf");
            fs::write(&file, include_bytes!("../output/pdf/B-destinazione.pdf"))?;
            let owner = primary(&dir.0)?;
            assert!(worker(&dir.0, std::slice::from_ref(&file))?
                .output()?
                .status
                .success());
            let ctx = Context::default();
            let mut studio = Studio::new(Engine::load(&library()?)?, false, None);
            studio.session = Some(session::Store::open(dir.0.canonicalize()?.join("Session"))?);
            studio.instance = Some(owner);
            studio.receive_instance_requests(&ctx)?;
            assert!(studio.opening.is_some());
            let request = studio.instance.as_ref().unwrap().peek()?.unwrap().id;
            studio.receive_instance_requests(&ctx)?;
            assert_eq!(
                studio.instance.as_ref().unwrap().peek()?.unwrap().id,
                request
            );
            studio.wait_for_open(&ctx)?;
            assert_eq!(studio.current().path.as_ref(), Some(&file));
            assert!(studio.instance.as_ref().unwrap().peek()?.is_none());
            studio.docs[0].needs_save = true;
            let old = studio.current().id;
            assert!(worker(&dir.0, &[file])?.output()?.status.success());
            studio.receive_instance_requests(&ctx)?;
            assert!(studio.opening.is_none());
            assert_eq!(studio.docs.len(), 1);
            assert!(studio.current().dirty());
            assert_eq!(studio.current().id, old);
            assert!(studio.instance.as_ref().unwrap().peek()?.is_none());
            Ok(())
        }

        #[test]
        fn queued_paths_survive_handoff_and_closing_process_has_one_successor() -> Result<()> {
            let fixture = Fixture::new()?;
            let owner = primary(&fixture.0)?;
            owner.mark_closing(false)?;
            let path = fixture.0.join("da aprire dopo la chiusura.pdf");
            let mut child = worker(&fixture.0, std::slice::from_ref(&path))?.spawn()?;
            thread::sleep(Duration::from_millis(150));
            assert!(
                child.try_wait()?.is_none(),
                "Secondary must wait for the closing owner"
            );
            drop(owner);
            let output = child.wait_with_output()?;
            assert!(output.status.success());
            let successor = primary(&fixture.0)?;
            let request = successor.peek()?.ok_or("Request lost during handoff")?;
            assert_eq!(request.path, Some(path));
            successor.acknowledge(&request)?;
            assert!(successor.peek()?.is_none());
            Ok(())
        }

        #[test]
        fn unsafe_or_oversized_ipc_is_rejected_and_raw_path_bytes_survive() -> Result<()> {
            use std::os::unix::fs::symlink;
            let fixture = Fixture::new()?;
            let owner = primary(&fixture.0)?;
            let raw = PathBuf::from(std::ffi::OsString::from_vec(
                b"/tmp/non-utf8-\xff.pdf".to_vec(),
            ));
            spool(&owner.inbox, std::slice::from_ref(&raw), false)?;
            let request = owner.peek()?.unwrap();
            assert_eq!(request.path, Some(raw));
            owner.acknowledge(&request)?;
            assert!(decode(&vec![0; MAX_PATH + 13]).is_err());
            assert!(!valid_request(&format!(
                "request-{}-{}.bin",
                "é".repeat(16),
                "f".repeat(32)
            )));
            let name = format!("request-{:032x}-{}.bin", 1, nonce()?);
            let path = owner.inbox.join(&name);
            let outside = fixture.0.join("not-a-request");
            write_fixture(&outside, MAGIC)?;
            symlink(&outside, &path)?;
            assert!(owner.peek().is_err());
            fs::remove_file(&path)?;
            write_fixture(&path, &encode(None)?)?;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
            assert!(owner.peek().is_err());
            Ok(())
        }

        #[test]
        fn incomplete_update_defers_old_image_without_consuming_queue_and_recovers() -> Result<()> {
            let fixture = Fixture::new()?;
            let owner = primary(&fixture.0)?;
            owner.mark_closing(true)?;
            drop(owner);
            let path = fixture.0.join("conservato durante aggiornamento.pdf");
            let result = claim_with_timeout(fixture.0.clone(), vec![path.clone()], Duration::ZERO);
            assert!(
                result.is_err(),
                "The old image must not adopt a pending update"
            );
            let marker_path = fixture.0.join("closing.json");
            let mut marker = closing(&marker_path)?.ok_or("Closing marker was consumed")?;
            assert_eq!(queued(&fixture.0.join("inbox"))?.len(), 1);
            // A failed updater cannot prevent a later manual recovery forever.
            marker.created = now()?.saturating_sub(31);
            atomic(&marker_path, &serde_json::to_vec(&marker)?)?;
            let successor = primary(&fixture.0)?;
            assert!(!marker_path.try_exists()?);
            let request = successor.peek()?.ok_or("Deferred path was lost")?;
            assert_eq!(request.path, Some(path));
            successor.acknowledge(&request)?;
            Ok(())
        }

        #[test]
        fn queued_request_prevents_close_until_the_current_owner_accepts_it() -> Result<()> {
            let fixture = Fixture::new()?;
            let owner = primary(&fixture.0)?;
            let path = fixture.0.join("ultimo clic prima di Esci.pdf");
            spool(&owner.inbox, std::slice::from_ref(&path), false)?;
            assert!(owner.mark_closing(false).is_err());
            assert!(!owner.directory.join("closing.json").try_exists()?);
            owner.mark_closing(true)?;
            assert!(
                closing(&owner.directory.join("closing.json"))?
                    .unwrap()
                    .update
            );
            owner.cancel_closing()?;
            let request = owner.peek()?.ok_or("Closing request missing")?;
            assert_eq!(request.path, Some(path));
            owner.acknowledge(&request)?;
            owner.mark_closing(false)?;
            assert!(closing(&owner.directory.join("closing.json"))?.is_some());
            Ok(())
        }
        fn write_fixture(path: &Path, bytes: &[u8]) -> Result<()> {
            let mut file = open(path, true)?;
            file.write_all(bytes)?;
            Ok(())
        }
    }
}

#[cfg(unix)]
pub(super) use native::{claim, Claim, Request, Service};

#[cfg(not(unix))]
pub(super) struct Service;
#[cfg(not(unix))]
pub(super) enum Claim {
    Primary(Service),
    Forwarded,
    Relaunch(PathBuf),
}
#[cfg(not(unix))]
pub(super) fn claim(_paths: Vec<PathBuf>) -> Result<Claim> {
    Ok(Claim::Primary(Service))
}
