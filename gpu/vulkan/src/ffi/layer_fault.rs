//! The Khronos validation layer faults when one thread destroys a validated instance while
//! another calls into a different one. The layer keeps a record for every instance and device
//! of the process in one map, which each entry point reads without a lock and which creation
//! and destruction change. This sequence contains no executor code.
use ash::{Entry, vk};
use std::sync::atomic::{AtomicBool, Ordering};

const CYCLES: usize = 4000;
const CALLERS: usize = 3;

/// Two idle instances fill the map's two inline slots, so the callers' records and the cycled
/// one share its hash table. Each caller reads its own adapter's properties, a call that only
/// looks its instance up. The fault is a caller reading through a record the cycle has freed.
#[test]
#[ignore = "faults inside the Khronos validation layer; EXACT_VULKAN_LAYER_FAULT selects it"]
fn validated_instances_on_two_threads_fault_in_the_layer() {
    // A suite that includes ignored tests must outlive this one.
    if std::env::var_os("EXACT_VULKAN_LAYER_FAULT").is_none() {
        return;
    }
    let layers = [c"VK_LAYER_KHRONOS_validation".as_ptr()];
    let info = vk::InstanceCreateInfo::default().enabled_layer_names(&layers);
    // SAFETY: Each call names an instance this test created and destroys only after every
    // thread using it has joined; no object is shared between two threads' calls.
    unsafe {
        let entry = Entry::load().unwrap();
        let open = || entry.create_instance(&info, None).unwrap();
        let idle = [open(), open()];
        let called: Vec<_> = (0..CALLERS).map(|_| open()).collect();
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            for instance in &called {
                let adapter = instance.enumerate_physical_devices().unwrap()[0];
                let done = &done;
                scope.spawn(move || {
                    while !done.load(Ordering::Relaxed) {
                        let _ = instance.get_physical_device_properties(adapter);
                    }
                });
            }
            for _ in 0..CYCLES {
                open().destroy_instance(None);
            }
            done.store(true, Ordering::Relaxed);
        });
        for instance in called.iter().chain(&idle) {
            instance.destroy_instance(None);
        }
    }
}
