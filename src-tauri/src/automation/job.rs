//! Job Windows : tout processus qui y est rattaché, avec ses descendants, s'arrête quand
//! Ferrite s'arrête, même brutalement. Rien de ce que l'agent a lancé ne survit à l'application.

use std::sync::LazyLock;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};

struct Job(HANDLE);
// Le handle d'un job peut être utilisé depuis n'importe quel thread.
unsafe impl Send for Job {}
unsafe impl Sync for Job {}

static JOB: LazyLock<Option<Job>> = LazyLock::new(|| unsafe {
    let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
    if h.is_null() {
        return None;
    }
    let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    let ok = SetInformationJobObject(
        h,
        JobObjectExtendedLimitInformation,
        &info as *const _ as *const _,
        std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
    );
    if ok == 0 {
        CloseHandle(h);
        return None;
    }
    // Volontairement jamais fermé : c'est la fin du processus Ferrite qui le ferme.
    Some(Job(h))
});

/// Rattache un processus au job. Ses futurs enfants en font partie automatiquement.
pub fn attach(pid: u32) -> bool {
    let Some(job) = JOB.as_ref() else { return false };
    unsafe {
        let p = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
        if p.is_null() {
            return false;
        }
        let ok = AssignProcessToJobObject(job.0, p) != 0;
        CloseHandle(p);
        ok
    }
}
