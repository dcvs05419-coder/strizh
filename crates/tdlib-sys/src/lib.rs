//! FFI for the TDLib JSON interface (`td_json_client.h`).
//!
//! This is the only crate that calls foreign code. It exposes safe functions
//! that copy every returned string before another call can invalidate it.

use std::ffi::{CStr, CString, NulError, c_char, c_double, c_int};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

// SAFETY: the declarations mirror `td_json_client.h`:
// int td_create_client_id(); void td_send(int, const char *);
// const char *td_receive(double); const char *td_execute(const char *);
unsafe extern "C" {
    fn td_create_client_id() -> c_int;
    fn td_send(client_id: c_int, request: *const c_char);
    fn td_receive(timeout: c_double) -> *const c_char;
    fn td_execute(request: *const c_char) -> *const c_char;
}

/// Serialises `td_execute` together with copying its result.
static EXECUTE_LOCK: Mutex<()> = Mutex::new(());
static RECEIVER_TAKEN: AtomicBool = AtomicBool::new(false);

/// Creates a new TDLib client instance and returns its identifier.
pub fn create_client_id() -> i32 {
    // SAFETY: the function takes no arguments and returns a plain integer.
    unsafe { td_create_client_id() }
}

/// Sends an asynchronous request. May be called from any thread.
pub fn send(client_id: i32, request: &str) -> Result<(), NulError> {
    let request = CString::new(request)?;
    // SAFETY: `request` is a NUL-terminated string that outlives the call.
    unsafe { td_send(client_id, request.as_ptr()) };
    Ok(())
}

/// Runs a request that TDLib documents as synchronous.
///
/// Returns `None` if TDLib returned a null pointer.
pub fn execute(request: &str) -> Result<Option<String>, NulError> {
    let request = CString::new(request)?;
    let _guard = EXECUTE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: `request` is a NUL-terminated string that outlives the call.
    let response = unsafe { td_execute(request.as_ptr()) };
    // SAFETY: a non-null result is a NUL-terminated string that stays valid
    // until the next `td_execute`/`td_receive` call on this thread; it is
    // copied here, before this thread can make another call.
    Ok(unsafe { copy_c_string(response) })
}

/// The single reader of TDLib updates and responses.
///
/// `td_receive` must never run on two threads at once, so only one value of
/// this type can ever exist and reading requires `&mut self`.
#[derive(Debug)]
pub struct Receiver {
    _private: (),
}

impl Receiver {
    /// Returns the receiver on the first call and `None` afterwards.
    pub fn take() -> Option<Self> {
        (!RECEIVER_TAKEN.swap(true, Ordering::SeqCst)).then_some(Self { _private: () })
    }

    /// Waits up to `timeout` for the next JSON object.
    pub fn receive(&mut self, timeout: Duration) -> Option<String> {
        // SAFETY: `&mut self` on the unique receiver rules out concurrent calls.
        let response = unsafe { td_receive(timeout.as_secs_f64()) };
        // SAFETY: same lifetime rule as in `execute`; copied immediately.
        unsafe { copy_c_string(response) }
    }
}

/// # Safety
///
/// `pointer` must be null or point to a NUL-terminated string that stays valid
/// for the duration of this call.
unsafe fn copy_c_string(pointer: *const c_char) -> Option<String> {
    if pointer.is_null() {
        return None;
    }
    // SAFETY: non-null and NUL-terminated per this function's contract.
    let text = unsafe { CStr::from_ptr(pointer) };
    Some(text.to_string_lossy().into_owned())
}
