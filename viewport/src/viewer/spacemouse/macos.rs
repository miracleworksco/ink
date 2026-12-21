use super::{FocusState, HidReportState, Shared, Status, VENDOR_3DCONNEXION, VENDOR_LOGITECH, parse_hid_report, strip_leading_report_id};
use std::ffi::{c_char, c_void};
use std::sync::{Arc, Mutex, Weak};

type CFAllocatorRef = *const c_void;
type CFArrayRef = *const c_void;
type CFDictionaryRef = *const c_void;
type CFIndex = isize;
type CFNumberRef = *const c_void;
type CFRunLoopRef = *mut c_void;
type CFRunLoopSourceRef = *mut c_void;
type CFStringRef = *const c_void;
type CFTypeRef = *const c_void;
type IOHIDDeviceRef = *mut c_void;
type IOHIDManagerRef = *mut c_void;
type IOReturn = i32;

const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const K_CF_NUMBER_SINT32_TYPE: CFIndex = 3;

const K_IOHID_OPTIONS_TYPE_NONE: u32 = 0x00;
const K_IOHID_OPTIONS_TYPE_SEIZE_DEVICE: u32 = 0x01;
const K_IO_RETURN_SUCCESS: IOReturn = 0;

/// HID Generic Desktop Usage Page (0x01) + Multi-Axis Controller Usage (0x08).
/// Automatically matches SpaceMouse 6-DOF pucks while excluding 2D CadMouse (Usage 0x02) and keyboards (0x06).
const HID_USAGE_PAGE_GENERIC_DESKTOP: i32 = 0x01;
const HID_USAGE_MULTI_AXIS_CONTROLLER: i32 = 0x08;

type IOHIDDeviceCallback = unsafe extern "C" fn(context: *mut c_void, result: IOReturn, sender: *mut c_void, device: IOHIDDeviceRef);
type IOHIDReportCallback =
    unsafe extern "C" fn(context: *mut c_void, result: IOReturn, sender: *mut c_void, report_type: u32, report_id: u32, report: *mut u8, report_length: CFIndex);

#[repr(C)]
struct CFRunLoopSourceContext {
    version: CFIndex,
    info: *mut c_void,
    retain: Option<unsafe extern "C" fn(*const c_void) -> *const c_void>,
    release: Option<unsafe extern "C" fn(*const c_void)>,
    copy_description: Option<unsafe extern "C" fn(*const c_void) -> *const c_void>,
    equal: Option<unsafe extern "C" fn(*const c_void, *const c_void) -> u8>,
    hash: Option<unsafe extern "C" fn(*const c_void) -> usize>,
    schedule: Option<unsafe extern "C" fn(*mut c_void, CFRunLoopRef, CFStringRef)>,
    cancel: Option<unsafe extern "C" fn(*mut c_void, CFRunLoopRef, CFStringRef)>,
    perform: Option<unsafe extern "C" fn(*mut c_void)>,
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFAllocatorDefault: CFAllocatorRef;
    static kCFRunLoopDefaultMode: CFStringRef;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    static kCFTypeArrayCallBacks: c_void;

    fn CFStringCreateWithCString(alloc: CFAllocatorRef, c_str: *const c_char, encoding: u32) -> CFStringRef;
    fn CFNumberCreate(alloc: CFAllocatorRef, the_type: CFIndex, value_ptr: *const c_void) -> CFNumberRef;
    fn CFDictionaryCreate(
        alloc: CFAllocatorRef,
        keys: *const *const c_void,
        values: *const *const c_void,
        num_values: CFIndex,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CFDictionaryRef;
    fn CFArrayCreate(alloc: CFAllocatorRef, values: *const *const c_void, num_values: CFIndex, callbacks: *const c_void) -> CFArrayRef;
    fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    fn CFRelease(cf: CFTypeRef);
    fn CFRunLoopGetCurrent() -> CFRunLoopRef;
    fn CFRunLoopRun();
    fn CFRunLoopStop(rl: CFRunLoopRef);
    fn CFRunLoopWakeUp(rl: CFRunLoopRef);
    fn CFRunLoopSourceCreate(allocator: CFAllocatorRef, order: CFIndex, context: *mut CFRunLoopSourceContext) -> CFRunLoopSourceRef;
    fn CFRunLoopAddSource(rl: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFStringRef);
    fn CFRunLoopRemoveSource(rl: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFStringRef);
    fn CFRunLoopSourceSignal(source: CFRunLoopSourceRef);
    fn CFRunLoopSourceInvalidate(source: CFRunLoopSourceRef);
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOHIDManagerCreate(allocator: CFAllocatorRef, options: u32) -> IOHIDManagerRef;
    fn IOHIDManagerSetDeviceMatchingMultiple(manager: IOHIDManagerRef, multiple: CFArrayRef);
    fn IOHIDManagerRegisterDeviceMatchingCallback(manager: IOHIDManagerRef, callback: IOHIDDeviceCallback, context: *mut c_void);
    fn IOHIDManagerRegisterDeviceRemovalCallback(manager: IOHIDManagerRef, callback: IOHIDDeviceCallback, context: *mut c_void);
    fn IOHIDManagerScheduleWithRunLoop(manager: IOHIDManagerRef, run_loop: CFRunLoopRef, run_loop_mode: CFStringRef);
    fn IOHIDManagerUnscheduleFromRunLoop(manager: IOHIDManagerRef, run_loop: CFRunLoopRef, run_loop_mode: CFStringRef);
    fn IOHIDManagerOpen(manager: IOHIDManagerRef, options: u32) -> IOReturn;
    fn IOHIDManagerClose(manager: IOHIDManagerRef, options: u32) -> IOReturn;

    fn IOHIDDeviceOpen(device: IOHIDDeviceRef, options: u32) -> IOReturn;
    fn IOHIDDeviceClose(device: IOHIDDeviceRef, options: u32) -> IOReturn;
    fn IOHIDDeviceScheduleWithRunLoop(device: IOHIDDeviceRef, run_loop: CFRunLoopRef, run_loop_mode: CFStringRef);
    fn IOHIDDeviceUnscheduleFromRunLoop(device: IOHIDDeviceRef, run_loop: CFRunLoopRef, run_loop_mode: CFStringRef);
    fn IOHIDDeviceRegisterInputReportCallback(device: IOHIDDeviceRef, report: *mut u8, report_length: CFIndex, callback: Option<IOHIDReportCallback>, context: *mut c_void);
}

struct TrackedDevice {
    device: IOHIDDeviceRef,
    report_buf: Box<[u8; 64]>,
    open_options: Option<u32>,
}

struct RunLoopContext {
    shared: Weak<Mutex<Shared>>,
    focus: Arc<FocusState>,
    wake: Box<dyn Fn() + Send>,
    run_loop: CFRunLoopRef,
    devices: Vec<TrackedDevice>,
    report_state: HidReportState,
    pressed_scratch: Vec<u32>,
}

impl RunLoopContext {
    fn sync_status(&self) {
        let connected = self.devices.iter().any(|d| d.open_options.is_some());
        let grabbed = self.devices.iter().any(|d| d.open_options == Some(K_IOHID_OPTIONS_TYPE_SEIZE_DEVICE));
        let status = Status { connected, grabbed };
        let Some(strong) = self.shared.upgrade() else { return };
        let changed = {
            let mut sh = strong.lock().unwrap();
            let diff = sh.status != status;
            sh.status = status;
            diff
        };
        if changed {
            (self.wake)();
        }
    }

    fn zero_shared(&mut self) {
        self.report_state.reset();
        self.pressed_scratch.clear();
        let Some(strong) = self.shared.upgrade() else { return };
        let changed = {
            let mut sh = strong.lock().unwrap();
            let had = sh.axes != [0.0; 6] || !sh.pressed.is_empty() || sh.status != Status::default();
            sh.axes = [0.0; 6];
            sh.pressed.clear();
            sh.status = Status::default();
            had
        };
        if changed {
            (self.wake)();
        }
    }

    unsafe fn open_device(dev: &mut TrackedDevice, run_loop: CFRunLoopRef, ctx_ptr: *mut c_void) {
        if dev.open_options.is_some() {
            return;
        }
        // Seize exclusively so 3DxWare / macOS stops moving the cursor while the viewer is focused.
        let seize_res = unsafe { IOHIDDeviceOpen(dev.device, K_IOHID_OPTIONS_TYPE_SEIZE_DEVICE) };
        let open_opts = if seize_res == K_IO_RETURN_SUCCESS {
            Some(K_IOHID_OPTIONS_TYPE_SEIZE_DEVICE)
        } else if unsafe { IOHIDDeviceOpen(dev.device, K_IOHID_OPTIONS_TYPE_NONE) } == K_IO_RETURN_SUCCESS {
            Some(K_IOHID_OPTIONS_TYPE_NONE)
        } else {
            None
        };
        if let Some(opts) = open_opts {
            dev.open_options = Some(opts);
            unsafe {
                IOHIDDeviceScheduleWithRunLoop(dev.device, run_loop, kCFRunLoopDefaultMode);
                IOHIDDeviceRegisterInputReportCallback(dev.device, dev.report_buf.as_mut_ptr(), dev.report_buf.len() as CFIndex, Some(on_input_report), ctx_ptr);
            }
        }
    }

    unsafe fn close_device(dev: &mut TrackedDevice, run_loop: CFRunLoopRef) {
        let Some(opts) = dev.open_options.take() else {
            return;
        };
        unsafe {
            IOHIDDeviceRegisterInputReportCallback(dev.device, dev.report_buf.as_mut_ptr(), dev.report_buf.len() as CFIndex, None, std::ptr::null_mut());
            IOHIDDeviceUnscheduleFromRunLoop(dev.device, run_loop, kCFRunLoopDefaultMode);
            let _ = IOHIDDeviceClose(dev.device, opts);
        }
    }

    unsafe fn reconcile_focus(&mut self, ctx_ptr: *mut c_void) {
        if self.shared.strong_count() == 0 {
            unsafe {
                self.close_all();
                CFRunLoopStop(self.run_loop);
            }
            return;
        }
        if self.focus.get() {
            let rl = self.run_loop;
            for dev in &mut self.devices {
                unsafe { Self::open_device(dev, rl, ctx_ptr) };
            }
            self.sync_status();
        } else {
            unsafe { self.close_all() };
            self.zero_shared();
        }
    }

    unsafe fn close_all(&mut self) {
        let rl = self.run_loop;
        for dev in &mut self.devices {
            unsafe { Self::close_device(dev, rl) };
        }
    }
}

unsafe extern "C" fn on_signal_perform(info: *mut c_void) {
    if info.is_null() {
        return;
    }
    // SAFETY: `info` points to the live `Box<RunLoopContext>` owned by `run_loop_thread`.
    let ctx = unsafe { &mut *info.cast::<RunLoopContext>() };
    unsafe { ctx.reconcile_focus(info) };
}

unsafe extern "C" fn on_device_matched(context: *mut c_void, _result: IOReturn, _sender: *mut c_void, device: IOHIDDeviceRef) {
    if context.is_null() || device.is_null() {
        return;
    }
    let ctx = unsafe { &mut *context.cast::<RunLoopContext>() };
    if ctx.devices.iter().any(|d| d.device == device) {
        return;
    }
    unsafe { CFRetain(device.cast()) };
    let mut tracked = TrackedDevice { device, report_buf: Box::new([0u8; 64]), open_options: None };
    if ctx.focus.get() && ctx.shared.strong_count() > 0 {
        unsafe { RunLoopContext::open_device(&mut tracked, ctx.run_loop, context) };
    }
    ctx.devices.push(tracked);
    ctx.sync_status();
}

unsafe extern "C" fn on_device_removed(context: *mut c_void, _result: IOReturn, _sender: *mut c_void, device: IOHIDDeviceRef) {
    if context.is_null() || device.is_null() {
        return;
    }
    let ctx = unsafe { &mut *context.cast::<RunLoopContext>() };
    let rl = ctx.run_loop;
    if let Some(pos) = ctx.devices.iter().position(|d| d.device == device) {
        let mut removed = ctx.devices.remove(pos);
        unsafe {
            RunLoopContext::close_device(&mut removed, rl);
            CFRelease(removed.device.cast());
        }
    }
    if ctx.devices.is_empty() {
        ctx.zero_shared();
    } else {
        ctx.sync_status();
    }
}

unsafe extern "C" fn on_input_report(context: *mut c_void, result: IOReturn, _sender: *mut c_void, _report_type: u32, report_id: u32, report: *mut u8, report_length: CFIndex) {
    if result != K_IO_RETURN_SUCCESS || context.is_null() || report.is_null() || report_length <= 0 {
        return;
    }
    let ctx = unsafe { &mut *context.cast::<RunLoopContext>() };
    if !ctx.focus.get() {
        return;
    }
    let raw = unsafe { std::slice::from_raw_parts(report, report_length as usize) };
    let payload = strip_leading_report_id(report_id, raw);
    ctx.pressed_scratch.clear();
    if !parse_hid_report(report_id, payload, &mut ctx.report_state, &mut ctx.pressed_scratch) {
        return;
    }
    let Some(strong) = ctx.shared.upgrade() else {
        unsafe {
            ctx.close_all();
            CFRunLoopStop(ctx.run_loop);
        }
        return;
    };
    {
        let mut sh = strong.lock().unwrap();
        sh.axes = ctx.report_state.axes;
        sh.pressed.append(&mut ctx.pressed_scratch);
    }
    (ctx.wake)();
}

unsafe fn make_matching_dict(vendor_id: u16) -> CFDictionaryRef {
    unsafe {
        let k_vendor = CFStringCreateWithCString(kCFAllocatorDefault, c"VendorID".as_ptr(), K_CF_STRING_ENCODING_UTF8);
        let k_page = CFStringCreateWithCString(kCFAllocatorDefault, c"DeviceUsagePage".as_ptr(), K_CF_STRING_ENCODING_UTF8);
        let k_usage = CFStringCreateWithCString(kCFAllocatorDefault, c"DeviceUsage".as_ptr(), K_CF_STRING_ENCODING_UTF8);

        let vendor = i32::from(vendor_id);
        let page = HID_USAGE_PAGE_GENERIC_DESKTOP;
        let usage = HID_USAGE_MULTI_AXIS_CONTROLLER;

        let v_vendor = CFNumberCreate(kCFAllocatorDefault, K_CF_NUMBER_SINT32_TYPE, (&raw const vendor).cast());
        let v_page = CFNumberCreate(kCFAllocatorDefault, K_CF_NUMBER_SINT32_TYPE, (&raw const page).cast());
        let v_usage = CFNumberCreate(kCFAllocatorDefault, K_CF_NUMBER_SINT32_TYPE, (&raw const usage).cast());

        let keys = [k_vendor, k_page, k_usage];
        let vals = [v_vendor, v_page, v_usage];
        let dict = CFDictionaryCreate(
            kCFAllocatorDefault,
            keys.as_ptr(),
            vals.as_ptr(),
            keys.len() as CFIndex,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        );

        for cf in [k_vendor, k_page, k_usage, v_vendor, v_page, v_usage] {
            if !cf.is_null() {
                CFRelease(cf);
            }
        }
        dict
    }
}

struct SendRunLoopHandle {
    run_loop: CFRunLoopRef,
    source: CFRunLoopSourceRef,
}

// SAFETY: `CFRunLoopWakeUp` and `CFRunLoopSourceSignal` are documented thread-safe by CoreFoundation.
unsafe impl Send for SendRunLoopHandle {}

impl SendRunLoopHandle {
    fn wake(&self) {
        // SAFETY: the handle retains both objects until the waker is dropped.
        unsafe {
            CFRunLoopSourceSignal(self.source);
            CFRunLoopWakeUp(self.run_loop);
        }
    }
}

impl Drop for SendRunLoopHandle {
    fn drop(&mut self) {
        unsafe {
            CFRelease(self.source.cast());
            CFRelease(self.run_loop.cast());
        }
    }
}

pub fn spawn(wake: impl Fn() + Send + 'static) -> Arc<Mutex<Shared>> {
    let shared = Arc::new(Mutex::new(Shared::default()));
    let focus = Arc::clone(&shared.lock().unwrap().focus);
    let weak = Arc::downgrade(&shared);
    std::thread::Builder::new().name("ink-spacemouse".into()).spawn(move || unsafe { run_loop_thread(weak, focus, Box::new(wake)) }).expect("spawn macOS spacemouse thread");
    shared
}

unsafe fn run_loop_thread(shared: Weak<Mutex<Shared>>, focus: Arc<FocusState>, wake: Box<dyn Fn() + Send>) {
    unsafe {
        let run_loop = CFRunLoopGetCurrent();
        let manager = IOHIDManagerCreate(kCFAllocatorDefault, K_IOHID_OPTIONS_TYPE_NONE);
        if manager.is_null() {
            return;
        }

        let mut ctx = Box::new(RunLoopContext {
            shared,
            focus: Arc::clone(&focus),
            wake,
            run_loop,
            devices: Vec::new(),
            report_state: HidReportState::default(),
            pressed_scratch: Vec::new(),
        });
        let ctx_ptr: *mut c_void = (&raw mut *ctx).cast();

        let mut source_ctx = CFRunLoopSourceContext {
            version: 0,
            info: ctx_ptr,
            retain: None,
            release: None,
            copy_description: None,
            equal: None,
            hash: None,
            schedule: None,
            cancel: None,
            perform: Some(on_signal_perform),
        };
        let source = CFRunLoopSourceCreate(kCFAllocatorDefault, 0, &raw mut source_ctx);
        if source.is_null() {
            CFRelease(manager.cast());
            return;
        }
        CFRunLoopAddSource(run_loop, source, kCFRunLoopDefaultMode);

        // Retain handles for the cross-thread focus/drop waker.
        CFRetain(run_loop.cast());
        CFRetain(source.cast());
        let handle = SendRunLoopHandle { run_loop, source };
        focus.set_waker(move || handle.wake());

        let d1 = make_matching_dict(VENDOR_3DCONNEXION);
        let d2 = make_matching_dict(VENDOR_LOGITECH);
        let dicts = [d1, d2];
        let arr = CFArrayCreate(kCFAllocatorDefault, dicts.as_ptr(), dicts.len() as CFIndex, &raw const kCFTypeArrayCallBacks);
        IOHIDManagerSetDeviceMatchingMultiple(manager, arr);
        CFRelease(arr);
        CFRelease(d1);
        CFRelease(d2);

        IOHIDManagerRegisterDeviceMatchingCallback(manager, on_device_matched, ctx_ptr);
        IOHIDManagerRegisterDeviceRemovalCallback(manager, on_device_removed, ctx_ptr);
        IOHIDManagerScheduleWithRunLoop(manager, run_loop, kCFRunLoopDefaultMode);
        let _ = IOHIDManagerOpen(manager, K_IOHID_OPTIONS_TYPE_NONE);

        if ctx.shared.strong_count() > 0 {
            CFRunLoopRun();
        }

        // Cleanup: unseize and release every device before closing the manager.
        focus.clear_waker();
        ctx.close_all();
        for dev in ctx.devices.drain(..) {
            CFRelease(dev.device.cast());
        }
        IOHIDManagerUnscheduleFromRunLoop(manager, run_loop, kCFRunLoopDefaultMode);
        let _ = IOHIDManagerClose(manager, K_IOHID_OPTIONS_TYPE_NONE);
        CFRelease(manager.cast());

        CFRunLoopRemoveSource(run_loop, source, kCFRunLoopDefaultMode);
        CFRunLoopSourceInvalidate(source);
        CFRelease(source.cast());
    }
}
