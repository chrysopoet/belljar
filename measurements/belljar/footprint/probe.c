// Prints this process's phys_footprint and resident size (task_info TASK_VM_INFO), then, with
// `hvf` as its argument, creates a VM and destroys it. Shared library pages are not in phys_footprint.
#include <mach/mach.h>
#include <mach/task_info.h>
#include <stdio.h>
#include <string.h>
#include <stdint.h>

#ifdef HVF_CALL
extern int hv_vm_create(void *config);
extern int hv_vm_destroy(void);
#endif

static void report(void) {
    uint32_t buf[128];
    mach_msg_type_number_t count = sizeof(buf) / sizeof(natural_t);
    if (task_info(mach_task_self(), TASK_VM_INFO, (task_info_t)buf, &count) != KERN_SUCCESS) return;
    uint64_t resident, footprint;
    memcpy(&resident, (char *)buf + 16, 8);
    memcpy(&footprint, (char *)buf + 144, 8);
    printf("{\"footprint_mib\": %.2f, \"resident_mib\": %.2f}\n",
           footprint / 1048576.0, resident / 1048576.0);
}

int main(int argc, char **argv) {
#ifdef HVF_CALL
    if (argc > 1 && strcmp(argv[1], "hvf") == 0) {
        if (hv_vm_create(0) != 0) return 1;
        report();   /* with the VM alive: the one line this mode prints */
        hv_vm_destroy();
        return 0;
    }
#endif
    (void)argc; (void)argv;
    report();
    return 0;
}
