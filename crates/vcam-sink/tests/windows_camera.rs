//! Vérifie que la caméra installée est vue par DirectShow, comme le ferait Discord ou OBS.
//! À lancer après l'installation : `cargo test -p vcam-sink --test windows_camera -- --ignored`
#![cfg(target_os = "windows")]

use std::ffi::c_void;
use std::ptr::null_mut;
use windows_sys::core::{GUID, HRESULT};
use windows_sys::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};

const SYSTEM_DEVICE_ENUM: GUID = GUID::from_u128(0x62be5d10_60eb_11d0_bd3b_00a0c911ce86);
const I_CREATE_DEV_ENUM: GUID = GUID::from_u128(0x29840822_5b84_11d0_bd3b_00a0c911ce86);
const VIDEO_INPUT: GUID = GUID::from_u128(0x860bb310_5d01_11d0_bd3b_00a0c911ce86);
const I_BASE_FILTER: GUID = GUID::from_u128(0x56a86895_0ad4_11ce_b03a_0020af0ba770);
const OPENCAM: GUID = GUID::from_u128(0x7a4b9c12_3e5f_4a8b_9c1d_2e3f4a5b6c7d);

// Positions dans les tables de méthodes COM.
const CREATE_CLASS_ENUMERATOR: usize = 3;
const ENUM_NEXT: usize = 3;
const PERSIST_GET_CLASS_ID: usize = 3;
const MONIKER_BIND_TO_OBJECT: usize = 8;

unsafe fn method<F: Copy>(object: *mut c_void, index: usize) -> F {
    let table = *(object as *const *const *const c_void);
    std::mem::transmute_copy(&*table.add(index))
}

#[test]
#[ignore = "demande que la caméra soit installée"]
fn installed_camera_is_listed_and_opens() {
    type Create = unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void, u32) -> HRESULT;
    type Next = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void, *mut u32) -> HRESULT;
    type Bind = unsafe extern "system" fn(
        *mut c_void, *mut c_void, *mut c_void, *const GUID, *mut *mut c_void,
    ) -> HRESULT;
    type ClassId = unsafe extern "system" fn(*mut c_void, *mut GUID) -> HRESULT;

    unsafe {
        assert!(CoInitializeEx(null_mut(), COINIT_MULTITHREADED as u32) >= 0);
        let mut devices = null_mut();
        let hr = CoCreateInstance(
            &SYSTEM_DEVICE_ENUM, null_mut(), CLSCTX_INPROC_SERVER, &I_CREATE_DEV_ENUM, &mut devices,
        );
        assert_eq!(hr, 0, "énumérateur DirectShow : {hr:#x}");

        let mut cameras = null_mut();
        let hr = method::<Create>(devices, CREATE_CLASS_ENUMERATOR)(devices, &VIDEO_INPUT, &mut cameras, 0);
        assert_eq!(hr, 0, "aucune caméra listée : {hr:#x}");

        let mut moniker = null_mut();
        let mut seen = Vec::new();
        while method::<Next>(cameras, ENUM_NEXT)(cameras, 1, &mut moniker, null_mut()) == 0 {
            let mut filter = null_mut();
            let hr = method::<Bind>(moniker, MONIKER_BIND_TO_OBJECT)(
                moniker, null_mut(), null_mut(), &I_BASE_FILTER, &mut filter,
            );
            if hr != 0 {
                seen.push(format!("ouverture refusée {hr:#x}"));
                continue;
            }
            let mut id: GUID = std::mem::zeroed();
            method::<ClassId>(filter, PERSIST_GET_CLASS_ID)(filter, &mut id);
            if (id.data1, id.data2, id.data3, id.data4)
                == (OPENCAM.data1, OPENCAM.data2, OPENCAM.data3, OPENCAM.data4)
            {
                return;
            }
            seen.push(format!("autre caméra {:#x}", id.data1));
        }
        panic!("OpenCam n'est pas dans la liste des caméras : {seen:?}");
    }
}
