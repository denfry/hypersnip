//! Load desktop libraries only when we need them. A missing X11 or font
//! library must not prevent a Wayland user from opening Settings (#6357).
use std::ffi::{CStr, c_char, c_int, c_void};

unsafe extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}

pub struct Library(*mut c_void);

impl Library {
    pub fn open(name: &CStr) -> Option<Self> {
        // RTLD_NOW. The resolved functions are used for the lifetime of the program.
        let handle = unsafe { dlopen(name.as_ptr(), 2) };
        (!handle.is_null()).then_some(Self(handle))
    }

    pub fn symbol(&self, name: &CStr) -> Option<*mut c_void> {
        let address = unsafe { dlsym(self.0, name.as_ptr()) };
        (!address.is_null()).then_some(address)
    }
}

macro_rules! library {
    ($name:ident, $soname:literal, { $($symbol:ident($($arg:ty),*) $(-> $out:ty)?;)* }) => {
        #[allow(non_snake_case)]
        struct $name {
            $($symbol: unsafe extern "C" fn($($arg),*) $(-> $out)?,)*
        }
        impl $name {
            fn get() -> Option<&'static Self> {
                static API: std::sync::OnceLock<Option<$name>> = std::sync::OnceLock::new();
                API.get_or_init(|| {
                    let library = crate::linux::library::Library::open($soname)?;
                    Some(Self {
                        $($symbol: {
                            let name = std::ffi::CStr::from_bytes_with_nul(concat!(stringify!($symbol), "\0").as_bytes()).ok()?;
                            // Each declaration below describes the C ABI of that named function.
                            unsafe { std::mem::transmute::<*mut std::ffi::c_void, unsafe extern "C" fn($($arg),*) $(-> $out)?>(library.symbol(name)?) }
                        },)*
                    })
                }).as_ref()
            }
        }
    };
}

pub(crate) use library;
