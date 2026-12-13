#![cfg_attr(all(windows, regis_compact_shim), no_std)]
#![cfg_attr(all(windows, regis_compact_shim), no_main)]
#![deny(unsafe_op_in_unsafe_fn)]

#[cfg(all(windows, regis_compact_shim))]
mod win {
    use core::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, GetLastError, HANDLE_FLAG_INHERIT, SetHandleInformation},
        System::{
            Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE},
            Environment::GetCommandLineW,
            LibraryLoader::GetModuleFileNameW,
            Threading::{
                CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
                ExitProcess, GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, STARTF_USESTDHANDLES,
                STARTUPINFOEXW, STARTUPINFOW, UpdateProcThreadAttribute, WaitForSingleObject,
            },
        },
    };

    fn run() -> u32 {
        static mut EXECUTABLE: [u16; 32768] = [0; 32768];
        let executable = unsafe { &mut *core::ptr::addr_of_mut!(EXECUTABLE) };
        let length = unsafe {
            GetModuleFileNameW(null_mut(), executable.as_mut_ptr(), executable.len() as u32)
        } as usize;
        if length == 0 || length == executable.len() {
            return unsafe { GetLastError() };
        }
        let Some(slash) = executable[..length].iter().rposition(|&c| c == 92) else {
            return 161;
        };
        let name = [114, 101, 103, 105, 115, 46, 101, 120, 101, 0];
        if slash + 1 + name.len() > executable.len() {
            return 206;
        }
        executable[slash + 1..slash + 1 + name.len()].copy_from_slice(&name);
        let mut startup: STARTUPINFOEXW = unsafe { core::mem::zeroed() };
        startup.StartupInfo.cb = core::mem::size_of::<STARTUPINFOW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
        startup.StartupInfo.hStdOutput = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
        startup.StartupInfo.hStdError = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
        let mut handles = [null_mut(); 3];
        let mut count = 0;
        for handle in [
            startup.StartupInfo.hStdInput,
            startup.StartupInfo.hStdOutput,
            startup.StartupInfo.hStdError,
        ] {
            if handle.is_null() || handle == (-1isize as _) || handles[..count].contains(&handle) {
                continue;
            }
            if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) }
                == 0
            {
                return unsafe { GetLastError() };
            }
            handles[count] = handle;
            count += 1;
        }
        static mut COMMAND: [u16; 32768] = [0; 32768];
        let command = unsafe { &mut *core::ptr::addr_of_mut!(COMMAND) };
        let original = unsafe { GetCommandLineW() };
        let mut terminated = false;
        for (index, unit) in command.iter_mut().enumerate() {
            *unit = unsafe { *original.add(index) };
            if *unit == 0 {
                terminated = true;
                break;
            }
        }
        if !terminated {
            return 206;
        }
        let mut child: PROCESS_INFORMATION = unsafe { core::mem::zeroed() };
        // The OS supplies the size. This aligned, fixed-size storage keeps the
        // no_std shim allocator-free. Never fall back to broad inheritance.
        let mut attrs = core::mem::MaybeUninit::<[usize; 128]>::uninit();
        let mut flags = 0;
        if count != 0 {
            let mut size = 0;
            unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size) };
            if size == 0 || size > core::mem::size_of_val(&attrs) {
                return 122;
            }
            startup.lpAttributeList = attrs.as_mut_ptr().cast();
            startup.StartupInfo.cb = core::mem::size_of::<STARTUPINFOEXW>() as u32;
            if unsafe {
                InitializeProcThreadAttributeList(startup.lpAttributeList, 1, 0, &mut size)
            } == 0
            {
                return unsafe { GetLastError() };
            }
            if unsafe {
                UpdateProcThreadAttribute(
                    startup.lpAttributeList,
                    0,
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                    handles.as_ptr().cast(),
                    core::mem::size_of_val(&handles[..count]),
                    null_mut(),
                    null(),
                )
            } == 0
            {
                let error = unsafe { GetLastError() };
                unsafe { DeleteProcThreadAttributeList(startup.lpAttributeList) };
                return error;
            }
            flags = EXTENDED_STARTUPINFO_PRESENT;
        }
        // Both the allowlist and attribute storage stay live through creation.
        let created = unsafe {
            CreateProcessW(
                executable.as_ptr(),
                command.as_mut_ptr(),
                null(),
                null(),
                (count != 0) as i32,
                flags,
                null(),
                null(),
                &startup.StartupInfo,
                &mut child,
            )
        };
        let error = unsafe { GetLastError() };
        if count != 0 {
            unsafe { DeleteProcThreadAttributeList(startup.lpAttributeList) };
        }
        if created == 0 {
            return error;
        }
        let thread_error = if unsafe { CloseHandle(child.hThread) } == 0 {
            unsafe { GetLastError() }
        } else {
            0
        };
        let waited = unsafe { WaitForSingleObject(child.hProcess, INFINITE) };
        let mut code = 0;
        let result = if waited != 0 || unsafe { GetExitCodeProcess(child.hProcess, &mut code) } == 0
        {
            unsafe { GetLastError() }
        } else {
            code
        };
        let process_error = if unsafe { CloseHandle(child.hProcess) } == 0 {
            unsafe { GetLastError() }
        } else {
            0
        };
        if thread_error != 0 {
            thread_error
        } else if process_error != 0 {
            process_error
        } else {
            result
        }
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn mainCRTStartup() -> ! {
        unsafe { ExitProcess(run()) }
    }

    #[panic_handler]
    fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
        unsafe { ExitProcess(1) }
    }
}

#[cfg(all(windows, not(regis_compact_shim)))]
fn main() {
    let result = std::env::current_exe().and_then(|executable| {
        std::process::Command::new(executable.with_file_name("regis.exe"))
            .args(std::env::args_os().skip(1))
            .status()
    });
    let code = match result {
        Ok(status) => status.code().expect("Windows process exit code"),
        Err(error) => {
            eprintln!("regis.com: {error}");
            error.raw_os_error().unwrap_or(1)
        }
    };
    std::process::exit(code);
}

#[cfg(not(windows))]
fn main() {
    eprintln!("regis.com requires Windows");
    std::process::exit(1);
}
