#import <Foundation/Foundation.h>
#import <libproc.h>
#import <mach/mach_time.h>
#import <sys/resource.h>

int main(int argc, char **argv) {
  @autoreleasepool {
    if (argc < 2) return 2;
    mach_timebase_info_data_t timebase;
    if (mach_timebase_info(&timebase) != KERN_SUCCESS || !timebase.numer || !timebase.denom) {
      fprintf(stderr, "Mach timebase unavailable; collect on a host with a valid timebase\n");
      return 1;
    }
    NSMutableDictionary *processes = [NSMutableDictionary dictionary];
    for (int i = 1; i < argc; i++) {
      int pid = atoi(argv[i]);
      struct rusage_info_v6 usage = {0};
      if (pid <= 0 || proc_pid_rusage(pid, RUSAGE_INFO_V6, (rusage_info_t *)&usage)) {
        fprintf(stderr, "process %d usage unavailable; repeat with a live, accessible process\n", pid);
        return 1;
      }
      uint64_t ids[1024];
      int bytes = proc_pidinfo(pid, PROC_PIDLISTTHREADS, 0, ids, sizeof(ids));
      if (bytes <= 0 || bytes >= (int)sizeof(ids) || bytes % (int)sizeof(ids[0])) {
        fprintf(stderr, "incomplete thread list for process %d; repeat with a complete thread snapshot\n", pid);
        return 1;
      }
      NSMutableDictionary *threads = [NSMutableDictionary dictionary];
      for (int j = 0; j < bytes / (int)sizeof(ids[0]); j++) {
        struct proc_threadinfo thread = {0};
        if (proc_pidinfo(pid, PROC_PIDTHREADINFO, ids[j], &thread, sizeof(thread)) != sizeof(thread)) {
          fprintf(stderr, "thread %llu of process %d unavailable; repeat with stable threads\n", ids[j], pid);
          return 1;
        }
        NSString *key = [NSString stringWithFormat:@"%llu:%s", ids[j], thread.pth_name];
        threads[key] = @[@(thread.pth_user_time + thread.pth_system_time)];
      }
      processes[@(pid).stringValue] = @{
        @"cpu": @(usage.ri_user_time + usage.ri_system_time),
        @"cycles": @(usage.ri_cycles),
        @"ins": @(usage.ri_instructions),
        @"threads": threads
      };
    }
    NSDictionary *result = @{@"nsPerTick": @((double)timebase.numer / timebase.denom), @"usage": processes};
    NSData *json = [NSJSONSerialization dataWithJSONObject:result options:0 error:nil];
    if (!json || fwrite(json.bytes, 1, json.length, stdout) != json.length) return 1;
  }
  return 0;
}
