// Darwin's <time.h> defines CLOCK_THREAD_CPUTIME_ID as 16.
unsafe extern "C" {
    #[cfg(debug_assertions)]
    fn _dyld_get_image_vmaddr_slide(image_index: u32) -> isize;
    fn clock_gettime_nsec_np(clock_id: u32) -> u64;
}
pub fn thread_cpu_ns() -> u64 {
    // SAFETY: this clock takes no pointers and reads only the calling thread.
    unsafe { clock_gettime_nsec_np(16) }
}

#[cfg(debug_assertions)]
pub fn start_capture(
    path: &std::path::Path,
) -> objc2::rc::Retained<objc2_metal::MTLCaptureManager> {
    use objc2_metal::*;
    let device = MTLCreateSystemDefaultDevice().unwrap();
    let desc = MTLCaptureDescriptor::new();
    let url = objc2_foundation::NSURL::from_file_path(path).unwrap();
    desc.setOutputURL(Some(&url));
    desc.setDestination(MTLCaptureDestination::GPUTraceDocument);
    // SAFETY: capture is serialized in an isolated process and the object is an MTLDevice.
    let manager = unsafe {
        desc.setCaptureObject(Some((*device).as_ref()));
        MTLCaptureManager::sharedCaptureManager()
    };
    assert!(
        manager.supportsDestination(MTLCaptureDestination::GPUTraceDocument),
        "set MTL_CAPTURE_ENABLED=1 before launch"
    );
    manager.startCaptureWithDescriptor_error(&desc).unwrap();
    manager
}

#[cfg(debug_assertions)]
pub fn executable_slide() -> u64 {
    // SAFETY: image zero is the running executable in this process.
    unsafe { _dyld_get_image_vmaddr_slide(0) as u64 }
}
