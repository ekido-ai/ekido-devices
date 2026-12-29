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
# Our small change lets the NPU do the big block of every layer. A local copy must already have it: git apply llama-big-block.patch
FetchContent_Declare(llama GIT_REPOSITORY https://github.com/ggml-org/llama.cpp GIT_TAG b1b770d90d94cad9e9ea5b993bdbc383a522fb28
  PATCH_COMMAND git apply --ignore-whitespace ${CMAKE_CURRENT_SOURCE_DIR}/llama-big-block.patch UPDATE_DISCONNECTED 1)
FetchContent_MakeAvailable(llama)

add_library(ekidoengine SHARED engine.cpp)
target_link_libraries(ekidoengine PRIVATE llama log)
target_link_options(ekidoengine PRIVATE -Wl,-z,max-page-size=16384 -Wl,--exclude-libs,ALL)

# Two tools for a phone's shell: how fast settings are, and what the app's own engine answers.
add_executable(ekidobench EXCLUDE_FROM_ALL bench.cpp)
target_link_libraries(ekidobench PRIVATE llama)
add_executable(ekidoanswers EXCLUDE_FROM_ALL answers.cpp)
target_link_libraries(ekidoanswers PRIVATE llama)
set_target_properties(ekidoengine ekidobench ekidoanswers PROPERTIES CXX_STANDARD 20 CXX_STANDARD_REQUIRED ON)
