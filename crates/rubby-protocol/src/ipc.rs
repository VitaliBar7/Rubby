//! Local IPC transport: Windows named pipes and Unix domain sockets.

use std::io::{self, Read, Write};

use crate::paths::{endpoint_name, ensure_runtime_dir};

pub struct LocalListener {
    inner: ListenerInner,
}

pub struct LocalStream {
    inner: StreamInner,
}

impl LocalListener {
    pub fn bind() -> io::Result<Self> {
        Self::bind_to(&endpoint_name())
    }

    pub fn bind_to(name: &str) -> io::Result<Self> {
        ensure_runtime_dir().map_err(io::Error::other)?;
        Ok(Self {
            inner: ListenerInner::bind(name)?,
        })
    }

    pub fn accept(&self) -> io::Result<LocalStream> {
        Ok(LocalStream {
            inner: self.inner.accept()?,
        })
    }
}

impl LocalStream {
    pub fn connect() -> io::Result<Self> {
        Self::connect_to(&endpoint_name())
    }

    pub fn connect_to(name: &str) -> io::Result<Self> {
        Ok(Self {
            inner: StreamInner::connect(name)?,
        })
    }

    pub fn endpoint_ready() -> bool {
        Self::endpoint_ready_at(&endpoint_name())
    }

    pub fn endpoint_ready_at(name: &str) -> bool {
        StreamInner::endpoint_ready(name)
    }

    pub fn try_clone(&self) -> io::Result<Self> {
        Ok(Self {
            inner: self.inner.try_clone()?,
        })
    }

    /// Non-blocking read. `Ok(None)` means no bytes are available yet.
    pub fn poll_read(&mut self, buf: &mut [u8]) -> io::Result<Option<usize>> {
        self.inner.poll_read(buf)
    }
}

impl Read for LocalStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

impl Write for LocalStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(unix)]
mod unix_imp {
    use std::fs;
    use std::io::{self, Read, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::Path;

    pub struct ListenerInner {
        listener: UnixListener,
    }

    pub struct StreamInner {
        stream: UnixStream,
    }

    impl ListenerInner {
        pub fn bind(path: &str) -> io::Result<Self> {
            let path = Path::new(path);
            if path.exists() {
                let _ = fs::remove_file(path);
            }
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            let listener = UnixListener::bind(path)?;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
            Ok(Self { listener })
        }

        pub fn accept(&self) -> io::Result<StreamInner> {
            let (stream, _) = self.listener.accept()?;
            stream.set_nonblocking(true)?;
            Ok(StreamInner { stream })
        }
    }

    impl StreamInner {
        pub fn endpoint_ready(path: &str) -> bool {
            Path::new(path).exists()
        }

        pub fn connect(path: &str) -> io::Result<Self> {
            let stream = UnixStream::connect(path)?;
            stream.set_nonblocking(true)?;
            Ok(Self { stream })
        }

        pub fn try_clone(&self) -> io::Result<Self> {
            Ok(Self {
                stream: self.stream.try_clone()?,
            })
        }

        pub fn poll_read(&mut self, buf: &mut [u8]) -> io::Result<Option<usize>> {
            match self.stream.read(buf) {
                Ok(n) => Ok(Some(n)),
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => Ok(None),
                Err(err) => Err(err),
            }
        }
    }

    impl Read for StreamInner {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            loop {
                match self.poll_read(buf)? {
                    Some(n) => return Ok(n),
                    None => std::thread::sleep(std::time::Duration::from_millis(8)),
                }
            }
        }
    }

    impl Write for StreamInner {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.stream.write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.stream.flush()
        }
    }

    pub use ListenerInner as ImpListener;
    pub use StreamInner as ImpStream;
}

#[cfg(windows)]
mod windows_imp {
    use std::io::{self, Read, Write};
    use std::ptr;
    use std::sync::Arc;

    use windows_sys::Win32::Foundation::{
        CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_BROKEN_PIPE, ERROR_NO_DATA,
        ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, ERROR_SEM_TIMEOUT,
        GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
        PeekNamedPipe, WaitNamedPipeW,
    };

    pub struct ListenerInner {
        name: Vec<u16>,
        pending: std::sync::Mutex<isize>,
    }

    unsafe impl Send for ListenerInner {}
    unsafe impl Sync for ListenerInner {}

    impl Drop for ListenerInner {
        fn drop(&mut self) {
            if let Ok(pending) = self.pending.lock()
                && *pending != 0
            {
                unsafe {
                    CloseHandle(*pending as HANDLE);
                }
            }
        }
    }

    pub struct StreamInner {
        handle: Arc<PipeHandle>,
    }

    struct PipeHandle {
        handle: HANDLE,
        server: bool,
    }

    unsafe impl Send for PipeHandle {}
    unsafe impl Sync for PipeHandle {}

    impl Drop for PipeHandle {
        fn drop(&mut self) {
            unsafe {
                if self.server {
                    DisconnectNamedPipe(self.handle);
                }
                CloseHandle(self.handle);
            }
        }
    }

    impl ListenerInner {
        pub fn bind(name: &str) -> io::Result<Self> {
            let wide_name = wide(name);
            let handle = create_server_pipe(&wide_name)?;
            Ok(Self {
                name: wide_name,
                pending: std::sync::Mutex::new(handle as isize),
            })
        }

        pub fn accept(&self) -> io::Result<StreamInner> {
            let handle = {
                let mut pending = self
                    .pending
                    .lock()
                    .map_err(|_| io::Error::other("pipe listener lock poisoned"))?;
                let current = *pending as HANDLE;
                *pending = 0;
                current
            };
            if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                return Err(io::Error::other("named pipe listener is closed"));
            }
            let connected = unsafe { ConnectNamedPipe(handle, ptr::null_mut()) };
            if connected == 0 {
                let err = unsafe { GetLastError() };
                if err != ERROR_PIPE_CONNECTED {
                    unsafe {
                        CloseHandle(handle);
                    }
                    if let Ok(next) = create_server_pipe(&self.name)
                        && let Ok(mut pending) = self.pending.lock()
                    {
                        *pending = next as isize;
                    }
                    return Err(last_error("ConnectNamedPipe"));
                }
            }
            if let Ok(next) = create_server_pipe(&self.name)
                && let Ok(mut pending) = self.pending.lock()
            {
                *pending = next as isize;
            }
            Ok(StreamInner {
                handle: Arc::new(PipeHandle {
                    handle,
                    server: true,
                }),
            })
        }
    }

    impl StreamInner {
        pub fn endpoint_ready(name: &str) -> bool {
            let wide_name = wide(name);
            let ready = unsafe { WaitNamedPipeW(wide_name.as_ptr(), 1) };
            if ready != 0 {
                return true;
            }
            matches!(
                unsafe { GetLastError() },
                ERROR_PIPE_BUSY | ERROR_SEM_TIMEOUT
            )
        }

        pub fn connect(name: &str) -> io::Result<Self> {
            let wide_name = wide(name);
            for attempt in 0..8 {
                let handle = unsafe {
                    CreateFileW(
                        wide_name.as_ptr(),
                        GENERIC_READ | GENERIC_WRITE,
                        0,
                        ptr::null(),
                        OPEN_EXISTING,
                        FILE_ATTRIBUTE_NORMAL,
                        ptr::null_mut(),
                    )
                };
                if handle != INVALID_HANDLE_VALUE {
                    return Ok(Self {
                        handle: Arc::new(PipeHandle {
                            handle,
                            server: false,
                        }),
                    });
                }
                let err = unsafe { GetLastError() };
                if err == ERROR_PIPE_BUSY {
                    unsafe {
                        WaitNamedPipeW(wide_name.as_ptr(), 100);
                    }
                    continue;
                }
                if err == 2 && attempt >= 1 {
                    return Err(last_error("CreateFileW named pipe"));
                }
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
            Err(last_error("CreateFileW named pipe"))
        }

        pub fn try_clone(&self) -> io::Result<Self> {
            let mut duplicated: HANDLE = INVALID_HANDLE_VALUE;
            let ok = unsafe {
                DuplicateHandle(
                    GetCurrentProcess(),
                    self.handle.handle,
                    GetCurrentProcess(),
                    &mut duplicated,
                    0,
                    0,
                    DUPLICATE_SAME_ACCESS,
                )
            };
            if ok == 0 {
                return Err(last_error("DuplicateHandle"));
            }
            Ok(Self {
                handle: Arc::new(PipeHandle {
                    handle: duplicated,
                    server: false,
                }),
            })
        }

        pub fn poll_read(&mut self, buf: &mut [u8]) -> io::Result<Option<usize>> {
            if buf.is_empty() {
                return Ok(Some(0));
            }
            let mut avail = 0u32;
            let peeked = unsafe {
                PeekNamedPipe(
                    self.handle.handle,
                    ptr::null_mut(),
                    0,
                    ptr::null_mut(),
                    &mut avail,
                    ptr::null_mut(),
                )
            };
            if peeked == 0 {
                let err = unsafe { GetLastError() };
                if matches!(
                    err,
                    ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED | ERROR_NO_DATA
                ) {
                    return Ok(Some(0));
                }
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            if avail == 0 {
                return Ok(None);
            }
            self.read(buf).map(Some)
        }
    }

    impl Read for StreamInner {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let mut read = 0u32;
            let ok = unsafe {
                ReadFile(
                    self.handle.handle,
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    &mut read,
                    ptr::null_mut(),
                )
            };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                if matches!(
                    err,
                    ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED | ERROR_NO_DATA
                ) {
                    return Ok(0);
                }
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            Ok(read as usize)
        }
    }

    impl Write for StreamInner {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let mut written = 0u32;
            let ok = unsafe {
                WriteFile(
                    self.handle.handle,
                    buf.as_ptr(),
                    buf.len() as u32,
                    &mut written,
                    ptr::null_mut(),
                )
            };
            if ok == 0 {
                return Err(last_error("WriteFile"));
            }
            Ok(written as usize)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn create_server_pipe(name: &[u16]) -> io::Result<HANDLE> {
        let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
        let sddl = wide("D:(A;;GA;;;OW)(A;;GA;;;SY)");
        let converted = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                ptr::null_mut(),
            )
        };
        let mut attrs = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let security = if converted != 0 {
            &attrs as *const SECURITY_ATTRIBUTES
        } else {
            ptr::null()
        };
        let handle = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                64 * 1024,
                64 * 1024,
                0,
                security,
            )
        };
        if converted != 0 && !descriptor.is_null() {
            local_free(descriptor);
        }
        if handle == INVALID_HANDLE_VALUE {
            return Err(last_error("CreateNamedPipeW"));
        }
        let _ = &mut attrs;
        Ok(handle)
    }

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn last_error(what: &str) -> io::Error {
        let err = unsafe { GetLastError() };
        io::Error::other(format!("{what} failed with Win32 error {err}"))
    }

    fn local_free(ptr: PSECURITY_DESCRIPTOR) {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn LocalFree(hmem: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
        }
        unsafe {
            LocalFree(ptr);
        }
    }

    pub use ListenerInner as ImpListener;
    pub use StreamInner as ImpStream;
}

#[cfg(unix)]
use unix_imp::{ImpListener as ListenerInner, ImpStream as StreamInner};
#[cfg(windows)]
use windows_imp::{ImpListener as ListenerInner, ImpStream as StreamInner};
