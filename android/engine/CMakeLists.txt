cmake_minimum_required(VERSION 3.22)
project(ekidoengine CXX C)

# The same llama.cpp version as our server (ekido-infra, models.lock.json). For a local copy: -DFETCHCONTENT_SOURCE_DIR_LLAMA=<folder>.
include(FetchContent)
set(BUILD_SHARED_LIBS OFF)
foreach(part COMMON TESTS TOOLS EXAMPLES SERVER APP UI)
  set(LLAMA_BUILD_${part} OFF CACHE BOOL "" FORCE)
endforeach()
set(GGML_NATIVE OFF CACHE BOOL "" FORCE)
set(GGML_OPENMP OFF CACHE BOOL "" FORCE)
set(GGML_LLAMAFILE OFF CACHE BOOL "" FORCE)
# Arm's own multiplication code (Apache 2.0, pinned by llama.cpp). The 8-bit model ran clearly faster with it on a Cortex-A78 phone, most of all when warm.
set(GGML_CPU_KLEIDIAI ON CACHE BOOL "" FORCE)
# Needs a chip from about 2018 or newer; the app checks for it and says so on an older phone.
set(GGML_CPU_ARM_ARCH "armv8.2-a+dotprod+fp16" CACHE STRING "" FORCE)
FetchContent_Declare(llama GIT_REPOSITORY https://github.com/ggml-org/llama.cpp GIT_TAG b1b770d90d94cad9e9ea5b993bdbc383a522fb28)
FetchContent_MakeAvailable(llama)

add_library(ekidoengine SHARED engine.cpp)
target_link_libraries(ekidoengine PRIVATE llama log)
target_link_options(ekidoengine PRIVATE -Wl,-z,max-page-size=16384 -Wl,--exclude-libs,ALL)

# Two tools for a phone's shell: how fast settings are, and what the app's own engine answers.
add_executable(ekidobench EXCLUDE_FROM_ALL bench.cpp)
target_link_libraries(ekidobench PRIVATE llama)
add_executable(ekidoanswers EXCLUDE_FROM_ALL answers.cpp)
target_link_libraries(ekidoanswers PRIVATE llama)
if(ANDROID)
  target_link_libraries(ekidoanswers PRIVATE log)
else()  # the test on an ARM Linux machine, see test/check.py
  find_package(JNI REQUIRED COMPONENTS JVM)
  find_package(OpenMP REQUIRED)
  target_include_directories(ekidoanswers PRIVATE test/include ${JNI_INCLUDE_DIRS})
  add_library(neuron SHARED test/neuron.cpp)
  target_include_directories(neuron PRIVATE test/include)
  target_link_libraries(neuron PRIVATE OpenMP::OpenMP_CXX)
  target_compile_options(neuron PRIVATE -O3 -march=armv8.2-a+dotprod+fp16)
  set_target_properties(neuron PROPERTIES OUTPUT_NAME neuronusdk_adapter.mtk CXX_STANDARD 20)
endif()
# With an NPU our own code does the CPU's part (fast.h), and calls Arm's functions directly. llama.cpp fetches and builds them.
FetchContent_GetProperties(KleidiAI SOURCE_DIR KLEIDIAI_SOURCE)
foreach(target ekidoengine ekidoanswers)
  target_include_directories(${target} PRIVATE ${KLEIDIAI_SOURCE})
  target_compile_options(${target} PRIVATE -march=armv8.2-a+dotprod+fp16)
endforeach()
set_target_properties(ekidoengine ekidobench ekidoanswers PROPERTIES CXX_STANDARD 20 CXX_STANDARD_REQUIRED ON)
