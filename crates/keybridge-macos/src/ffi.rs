//! Direct macOS framework bindings for power notifications, HID monitoring, and permission probes.

#![allow(unsafe_code)]

use std::ffi::c_void;

use core_foundation_sys::{
    array::CFArrayRef,
    base::{CFAllocatorRef, CFTypeRef},
    mach_port::CFMachPortRef,
    runloop::{CFRunLoopRef, CFRunLoopSourceRef},
    set::CFSetRef,
    string::CFStringRef,
};

pub const IO_OBJECT_NULL: u32 = 0;
pub const K_IO_RETURN_SUCCESS: i32 = 0;
pub const K_IO_HID_OPTIONS_TYPE_NONE: u32 = 0;

// sys_iokit (0xE000_0000) | sub_iokit_common (0) | message
pub const K_IO_MESSAGE_CAN_SYSTEM_SLEEP: u32 = 0xE000_0270;
pub const K_IO_MESSAGE_SYSTEM_WILL_SLEEP: u32 = 0xE000_0280;
pub const K_IO_MESSAGE_SYSTEM_WILL_NOT_SLEEP: u32 = 0xE000_0290;
pub const K_IO_MESSAGE_SYSTEM_HAS_POWERED_ON: u32 = 0xE000_0300;
pub const K_IO_MESSAGE_SYSTEM_WILL_POWER_ON: u32 = 0xE000_0320;

pub const K_HID_PAGE_GENERIC_DESKTOP: i32 = 0x01;
pub const K_HID_USAGE_GD_KEYBOARD: i32 = 0x06;
pub const K_HID_USAGE_GD_KEYPAD: i32 = 0x07;

#[repr(C)]
pub struct __IONotificationPort(c_void);
pub type IONotificationPortRef = *mut __IONotificationPort;

#[repr(C)]
pub struct __IOHIDManager(c_void);
pub type IOHIDManagerRef = *mut __IOHIDManager;

#[repr(C)]
pub struct __IOHIDDevice(c_void);
pub type IOHIDDeviceRef = *mut __IOHIDDevice;

pub type IOServiceInterestCallback = extern "C" fn(
    refcon: *mut c_void,
    service: u32,
    message_type: u32,
    message_argument: *mut c_void,
);

pub type IOHIDDeviceCallback =
    extern "C" fn(context: *mut c_void, result: i32, sender: *mut c_void, device: IOHIDDeviceRef);

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    pub fn CGEventSourceKeyState(state_id: i32, key: u16) -> bool;
    pub fn CGPreflightListenEventAccess() -> bool;
    pub fn CGPreflightPostEventAccess() -> bool;
    pub fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    pub fn AXIsProcessTrusted() -> u8;
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    pub fn IORegisterForSystemPower(
        refcon: *mut c_void,
        the_port_ref: *mut IONotificationPortRef,
        callback: IOServiceInterestCallback,
        notifier: *mut u32,
    ) -> u32;
    pub fn IOAllowPowerChange(kernel_port: u32, notification_id: isize) -> i32;
    pub fn IODeregisterForSystemPower(notifier: *mut u32) -> i32;
    pub fn IONotificationPortGetRunLoopSource(notify: IONotificationPortRef) -> CFRunLoopSourceRef;
    pub fn IONotificationPortDestroy(notify: IONotificationPortRef);
    pub fn IOServiceClose(connect: u32) -> i32;

    pub fn IOHIDManagerCreate(allocator: CFAllocatorRef, options: u32) -> IOHIDManagerRef;
    pub fn IOHIDManagerSetDeviceMatchingMultiple(manager: IOHIDManagerRef, multiple: CFArrayRef);
    pub fn IOHIDManagerRegisterDeviceMatchingCallback(
        manager: IOHIDManagerRef,
        callback: Option<IOHIDDeviceCallback>,
        context: *mut c_void,
    );
    pub fn IOHIDManagerRegisterDeviceRemovalCallback(
        manager: IOHIDManagerRef,
        callback: Option<IOHIDDeviceCallback>,
        context: *mut c_void,
    );
    pub fn IOHIDManagerScheduleWithRunLoop(
        manager: IOHIDManagerRef,
        run_loop: CFRunLoopRef,
        run_loop_mode: CFStringRef,
    );
    pub fn IOHIDManagerUnscheduleFromRunLoop(
        manager: IOHIDManagerRef,
        run_loop: CFRunLoopRef,
        run_loop_mode: CFStringRef,
    );
    pub fn IOHIDManagerOpen(manager: IOHIDManagerRef, options: u32) -> i32;
    pub fn IOHIDManagerClose(manager: IOHIDManagerRef, options: u32) -> i32;
    pub fn IOHIDManagerCopyDevices(manager: IOHIDManagerRef) -> CFSetRef;
}

/// Safe wrapper to release a Core Foundation object when non-null.
pub unsafe fn cf_release(ptr: CFTypeRef) {
    if !ptr.is_null() {
        unsafe {
            core_foundation_sys::base::CFRelease(ptr);
        }
    }
}
