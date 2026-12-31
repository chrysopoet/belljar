// macOS host control. Sample our own task, with no guest or other threads.
#include <libproc.h>
#include <mach/mach.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <unistd.h>

#define CHECK(test) do { if (!(test)) { fprintf(stderr, "%s failed\n", #test); exit(1); } } while (0)
enum { mib = 1 << 20, block = 2 * mib, bytes = 32 * block };

struct reading {
    int64_t task, usage, reusable;
};

static struct reading sample(void) {
    task_vm_info_data_t vm = {0};
    mach_msg_type_number_t count = TASK_VM_INFO_COUNT;
    CHECK(task_info(mach_task_self(), TASK_VM_INFO, (task_info_t)&vm, &count) == KERN_SUCCESS);
    CHECK(count >= TASK_VM_INFO_REV1_COUNT);
    struct rusage_info_v2 usage = {0};
    CHECK(proc_pid_rusage(getpid(), RUSAGE_INFO_V2, (rusage_info_t *)&usage) == 0);
    return (struct reading){vm.phys_footprint, usage.ri_phys_footprint, vm.reusable};
}

static int charged(int64_t task, int64_t usage, int64_t live) {
    return task >= live - mib && usage >= live - mib;
}

int main(int argc, char **argv) {
    if (argc == 2 && !strcmp(argv[1], "control")) {
        CHECK(charged(bytes, bytes, bytes));
        CHECK(!charged(bytes / 2, bytes, bytes));
        CHECK(!charged(bytes, 0, bytes / 4));
        return 0;
    }
    CHECK(argc == 3);
    int replace = !strcmp(argv[1], "replace");
    int reuse = !strcmp(argv[1], "reuse");
    CHECK(replace || reuse || !strcmp(argv[1], "release"));
    int stride = !strcmp(argv[2], "full") ? 1 : 4;
    CHECK(stride == 1 || !strcmp(argv[2], "sparse"));
    int page = getpagesize();
    CHECK(page >= 4096 && block % (page * stride) == 0);
    char resident[bytes / 4096] = {0};
    int flags = MAP_ANON | MAP_PRIVATE;
    int prot = PROT_READ | PROT_WRITE;
    unsigned char *p = mmap(NULL, bytes, prot, flags, -1, 0);
    CHECK(p != MAP_FAILED);
    CHECK(mincore(p, bytes, resident) == 0);
    struct reading base = sample();
    memset(p, 0x31, bytes);
    struct reading initial = sample();
    CHECK(charged(initial.task - base.task, initial.usage - base.usage, bytes));
    for (int i = 0; i < bytes; i += block) {
        if (replace) {
            CHECK(mmap(p + i, block, prot, flags | MAP_FIXED, -1, 0) == p + i);
        } else {
            CHECK(madvise(p + i, block, MADV_FREE_REUSABLE) == 0);
        }
    }
    struct reading released = sample();
    if (reuse) {
        for (int i = 0; i < bytes; i += block)
            CHECK(madvise(p + i, block, MADV_FREE_REUSE) == 0);
    }
    struct reading prepared = sample();
    for (int i = 0; i < bytes; i += page * stride)
        memset(p + i, 0x52, page);
    struct reading after = sample();
    CHECK(mincore(p, bytes, resident) == 0);
    for (int i = 0; i < bytes; i += page * stride) {
        CHECK(resident[i / page] & MINCORE_INCORE);
        CHECK(p[i] == 0x52 && p[i + page - 1] == 0x52);
    }
    CHECK(munmap(p, bytes) == 0);
    int64_t live = bytes / stride;
    int64_t task = after.task - base.task, usage = after.usage - base.usage;
    printf("{\"released\":%lld,\"prepared\":%lld,\"task\":%lld,\"usage\":%lld,"
           "\"reusable\":%lld,\"live\":%lld,\"charged\":%s}\n",
           released.task - base.task, prepared.task - base.task, task, usage,
           after.reusable - base.reusable, live, charged(task, usage, live) ? "true" : "false");
    return 0;
}
