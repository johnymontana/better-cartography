use std::ffi::CStr;

#[cfg(not(feature = "rusqlite"))]
use std::ffi::c_int;
#[cfg(any(not(target_os = "ios"), not(feature = "rusqlite")))]
use std::{
    ffi::{c_char, c_void},
    ptr,
};

#[cfg(not(target_os = "ios"))]
fn projection() {
    unsafe extern "C" {
        fn proj_create(context: *mut c_void, definition: *const c_char) -> *mut c_void;
        fn proj_destroy(projection: *mut c_void) -> *mut c_void;
        #[cfg(not(static_control))]
        fn GDALVersionInfo(key: *const c_char) -> *const c_char;
    }
    // SAFETY: a null context selects the default. The strings are static C strings.
    unsafe {
        #[cfg(not(static_control))]
        {
            let version = CStr::from_ptr(GDALVersionInfo(c"RELEASE_NAME".as_ptr()));
            print!("GDAL={} ", version.to_string_lossy());
        }
        let pj = proj_create(ptr::null_mut(), c"EPSG:4326".as_ptr());
        assert!(!pj.is_null(), "PROJ failed to read proj.db");
        proj_destroy(pj);
        print!("PROJ=EPSG:4326 ");
    }
}

const SQL: &CStr = c"CREATE TABLE tiles (data BLOB); INSERT INTO tiles VALUES (x'010203');";

#[cfg(feature = "rusqlite")]
fn sqlite() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(SQL.to_str().unwrap()).unwrap();
    println!("rusqlite SQLite={}", rusqlite::version());
}

#[cfg(not(feature = "rusqlite"))]
fn sqlite() {
    type Callback =
        unsafe extern "C" fn(*mut c_void, c_int, *mut *mut c_char, *mut *mut c_char) -> c_int;
    unsafe extern "C" {
        fn sqlite3_open_v2(
            name: *const c_char,
            db: *mut *mut c_void,
            flags: c_int,
            vfs: *const c_char,
        ) -> c_int;
        fn sqlite3_exec(
            db: *mut c_void,
            sql: *const c_char,
            callback: Option<Callback>,
            data: *mut c_void,
            err: *mut *mut c_char,
        ) -> c_int;
        fn sqlite3_close(db: *mut c_void) -> c_int;
        fn sqlite3_libversion() -> *const c_char;
    }
    let mut db = ptr::null_mut();
    // SAFETY: give SQLite a writable handle slot, omit callbacks and error
    // messages, close the handle exactly once. libversion is a static string.
    unsafe {
        let flags = 2 | 4; // READWRITE | CREATE
        assert_eq!(
            sqlite3_open_v2(c":memory:".as_ptr(), &mut db, flags, ptr::null()),
            0
        );
        let rc = sqlite3_exec(db, SQL.as_ptr(), None, ptr::null_mut(), ptr::null_mut());
        assert_eq!(sqlite3_close(db), 0);
        assert_eq!(rc, 0);
        println!(
            "hand SQLite={}",
            CStr::from_ptr(sqlite3_libversion()).to_string_lossy()
        );
    }
}

fn main() {
    #[cfg(not(target_os = "ios"))]
    projection();
    sqlite();
}
