#import <Metal/Metal.h>
#include <mach/mach.h>

// Bound the Metal working-set recommendation by reclaimable unified memory.
uint64_t xync_host_available(void) {
    @autoreleasepool {
        mach_port_t host = mach_host_self();
        vm_statistics64_data_t vm = {0};
        mach_msg_type_number_t count = HOST_VM_INFO64_COUNT;
        vm_size_t pageSize = 0;
        kern_return_t stats = host_statistics64(host, HOST_VM_INFO64, (host_info64_t)&vm, &count);
        kern_return_t page = host_page_size(host, &pageSize);
        mach_port_deallocate(mach_task_self(), host);
        if (stats != KERN_SUCCESS || page != KERN_SUCCESS) return 0;
        uint64_t available = ((uint64_t)vm.free_count + vm.inactive_count) * pageSize;
        return available;
    }
}

uint64_t xync_metal_budget(void) {
    @autoreleasepool {
        id<MTLDevice> device = MTLCreateSystemDefaultDevice();
        if (!device) return 0;
        uint64_t available = xync_host_available();
        return MIN((uint64_t)device.recommendedMaxWorkingSetSize, available);
    }
}
