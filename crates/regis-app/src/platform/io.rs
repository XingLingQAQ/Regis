use std::{
    io,
    os::windows::io::{AsRawHandle, OwnedHandle},
};
use windows_sys::Win32::{
    Foundation::{ERROR_NOT_FOUND, ERROR_OPERATION_ABORTED, GetLastError},
    System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
};

pub(crate) fn cancel(handle: &OwnedHandle, operation: &OVERLAPPED) -> io::Result<()> {
    let cancellation = if unsafe { CancelIoEx(handle.as_raw_handle(), operation) } == 0 {
        unsafe { GetLastError() }
    } else {
        0
    };
    // The OVERLAPPED and its buffer must outlive completion.
    let mut transferred = 0;
    let completion =
        if unsafe { GetOverlappedResult(handle.as_raw_handle(), operation, &mut transferred, 1) }
            == 0
        {
            unsafe { GetLastError() }
        } else {
            0
        };
    if cancellation != 0 && cancellation != ERROR_NOT_FOUND {
        return Err(io::Error::other(format!(
            "CancelIoEx: {}; completion status: {completion}",
            io::Error::from_raw_os_error(cancellation as i32),
        )));
    }
    if completion != 0 && completion != ERROR_OPERATION_ABORTED {
        return Err(io::Error::from_raw_os_error(completion as i32));
    }
    Ok(())
}
