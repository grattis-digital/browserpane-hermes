// SPDX-License-Identifier: AGPL-3.0-only
// Creates each SPIR-V compute program named on the command line as a pipeline
// with the tail's layout and prints the driver's compile statistics, one line
// per program. With DUMP=<directory> it also writes the driver's internal
// representations (for V3DV: the final NIR and the QPU assembly).
//
// These are properties of compiled programs. Nothing is dispatched.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <vulkan/vulkan.h>

#define OK(call)                                           \
    do {                                                   \
        VkResult result_ = (call);                         \
        if (result_ != VK_SUCCESS) {                       \
            fprintf(stderr, "%s -> %d\n", #call, result_); \
            exit(1);                                       \
        }                                                  \
    } while (0)

static VkDevice device;
static VkPipelineLayout layout;
static PFN_vkGetPipelineExecutableStatisticsKHR get_statistics;
static PFN_vkGetPipelineExecutableInternalRepresentationsKHR get_representations;

static void open_device(void) {
    VkApplicationInfo app = {.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO, .apiVersion = VK_API_VERSION_1_2};
    VkInstanceCreateInfo instance_info = {.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, .pApplicationInfo = &app};
    VkInstance instance;
    OK(vkCreateInstance(&instance_info, NULL, &instance));
    uint32_t count = 1;
    VkPhysicalDevice physical;
    VkResult found = vkEnumeratePhysicalDevices(instance, &count, &physical);
    if ((found != VK_SUCCESS && found != VK_INCOMPLETE) || count != 1) {
        fprintf(stderr, "no Vulkan device\n");
        exit(1);
    }
    VkPhysicalDeviceProperties properties;
    vkGetPhysicalDeviceProperties(physical, &properties);
    printf("# device: %s, driver %u.%u.%u\n", properties.deviceName, VK_VERSION_MAJOR(properties.driverVersion),
           VK_VERSION_MINOR(properties.driverVersion), VK_VERSION_PATCH(properties.driverVersion));
    float priority = 1;
    VkDeviceQueueCreateInfo queue = {
        .sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, .queueCount = 1, .pQueuePriorities = &priority};
    VkPhysicalDevicePipelineExecutablePropertiesFeaturesKHR feature = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PIPELINE_EXECUTABLE_PROPERTIES_FEATURES_KHR,
        .pipelineExecutableInfo = VK_TRUE};
    const char *extensions[] = {VK_KHR_PIPELINE_EXECUTABLE_PROPERTIES_EXTENSION_NAME};
    VkDeviceCreateInfo device_info = {
        .sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
        .pNext = &feature,
        .queueCreateInfoCount = 1,
        .pQueueCreateInfos = &queue,
        .enabledExtensionCount = 1,
        .ppEnabledExtensionNames = extensions};
    OK(vkCreateDevice(physical, &device_info, NULL, &device));
    get_statistics = (PFN_vkGetPipelineExecutableStatisticsKHR)vkGetDeviceProcAddr(
        device, "vkGetPipelineExecutableStatisticsKHR");
    get_representations = (PFN_vkGetPipelineExecutableInternalRepresentationsKHR)vkGetDeviceProcAddr(
        device, "vkGetPipelineExecutableInternalRepresentationsKHR");
    if (!get_statistics || !get_representations) {
        fprintf(stderr, "no pipeline executable properties\n");
        exit(1);
    }
}

// The tail's layout: two storage images, three storage buffers and 64 bytes
// of push constants (`Tail::open` and `TailParams`).
static void create_layout(void) {
    VkDescriptorSetLayoutBinding bindings[5];
    for (uint32_t i = 0; i < 5; i++) {
        bindings[i] = (VkDescriptorSetLayoutBinding){
            .binding = i,
            .descriptorType = i < 2 ? VK_DESCRIPTOR_TYPE_STORAGE_IMAGE : VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
            .descriptorCount = 1,
            .stageFlags = VK_SHADER_STAGE_COMPUTE_BIT};
    }
    VkDescriptorSetLayoutCreateInfo set_info = {
        .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO, .bindingCount = 5, .pBindings = bindings};
    VkDescriptorSetLayout set;
    OK(vkCreateDescriptorSetLayout(device, &set_info, NULL, &set));
    VkPushConstantRange range = {.stageFlags = VK_SHADER_STAGE_COMPUTE_BIT, .size = 64};
    VkPipelineLayoutCreateInfo layout_info = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
        .setLayoutCount = 1,
        .pSetLayouts = &set,
        .pushConstantRangeCount = 1,
        .pPushConstantRanges = &range};
    OK(vkCreatePipelineLayout(device, &layout_info, NULL, &layout));
}

static void print_statistics(const char *name, const VkPipelineExecutableInfoKHR *executable) {
    VkPipelineExecutableStatisticKHR statistics[16];
    uint32_t count = 16;
    for (uint32_t i = 0; i < count; i++) {
        statistics[i] = (VkPipelineExecutableStatisticKHR){.sType = VK_STRUCTURE_TYPE_PIPELINE_EXECUTABLE_STATISTIC_KHR};
    }
    VkResult got = get_statistics(device, executable, &count, statistics);
    if (got != VK_SUCCESS && got != VK_INCOMPLETE) {
        fprintf(stderr, "%s: statistics -> %d\n", name, got);
        exit(1);
    }
    printf("%s", name);
    for (uint32_t i = 0; i < count; i++) {
        if (statistics[i].format == VK_PIPELINE_EXECUTABLE_STATISTIC_FORMAT_UINT64_KHR) {
            printf(" %s=%llu", statistics[i].name, (unsigned long long)statistics[i].value.u64);
        }
    }
    printf("\n");
}

static void dump_representations(const char *directory, const char *name, const VkPipelineExecutableInfoKHR *executable) {
    VkPipelineExecutableInternalRepresentationKHR representations[8];
    uint32_t count = 8;
    for (uint32_t i = 0; i < count; i++) {
        representations[i] = (VkPipelineExecutableInternalRepresentationKHR){
            .sType = VK_STRUCTURE_TYPE_PIPELINE_EXECUTABLE_INTERNAL_REPRESENTATION_KHR};
    }
    OK(get_representations(device, executable, &count, representations));
    for (uint32_t i = 0; i < count; i++) {
        representations[i].pData = malloc(representations[i].dataSize);
        if (!representations[i].pData) exit(1);
    }
    OK(get_representations(device, executable, &count, representations));
    for (uint32_t i = 0; i < count; i++) {
        char path[512];
        snprintf(path, sizeof path, "%s/%s.%u.txt", directory, name, i);
        FILE *out = fopen(path, "w");
        if (!out) {
            fprintf(stderr, "cannot write %s\n", path);
            exit(1);
        }
        fprintf(out, "# %s: %s\n", representations[i].name, representations[i].description);
        fwrite(representations[i].pData, 1, representations[i].dataSize, out);
        fclose(out);
        free(representations[i].pData);
    }
}

int main(int argc, char **argv) {
    const char *dump = getenv("DUMP");
    open_device();
    create_layout();
    for (int argument = 1; argument < argc; argument++) {
        static uint32_t code[65536];
        FILE *file = fopen(argv[argument], "rb");
        if (!file) {
            fprintf(stderr, "cannot read %s\n", argv[argument]);
            return 1;
        }
        size_t bytes = fread(code, 1, sizeof code, file);
        fclose(file);
        VkShaderModuleCreateInfo module_info = {
            .sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO, .codeSize = bytes, .pCode = code};
        VkShaderModule module;
        OK(vkCreateShaderModule(device, &module_info, NULL, &module));
        VkPipelineCreateFlags flags = VK_PIPELINE_CREATE_CAPTURE_STATISTICS_BIT_KHR;
        if (dump) flags |= VK_PIPELINE_CREATE_CAPTURE_INTERNAL_REPRESENTATIONS_BIT_KHR;
        VkComputePipelineCreateInfo info = {
            .sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO,
            .flags = flags,
            .stage = {.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                      .stage = VK_SHADER_STAGE_COMPUTE_BIT,
                      .module = module,
                      .pName = "main"},
            .layout = layout};
        VkPipeline pipeline;
        OK(vkCreateComputePipelines(device, VK_NULL_HANDLE, 1, &info, NULL, &pipeline));
        const char *name = strrchr(argv[argument], '/');
        name = name ? name + 1 : argv[argument];
        VkPipelineExecutableInfoKHR executable = {
            .sType = VK_STRUCTURE_TYPE_PIPELINE_EXECUTABLE_INFO_KHR, .pipeline = pipeline};
        print_statistics(name, &executable);
        if (dump) dump_representations(dump, name, &executable);
        vkDestroyPipeline(device, pipeline, NULL);
        vkDestroyShaderModule(device, module, NULL);
    }
    return 0;
}
