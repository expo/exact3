// Runs the spike's start when the library is loaded into the app.
extern void exact_spike_ios_start(void);
__attribute__((constructor)) static void start(void) { exact_spike_ios_start(); }
