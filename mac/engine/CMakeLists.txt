# The Windows app's engine helper, built for Metal. One source, so both desktops answer the same way.
cmake_minimum_required(VERSION 3.22)
# The oldest macOS llama.cpp is made for (its build-xcframework.sh). Without it the engine starts on this Mac's version or newer only.
set(CMAKE_OSX_DEPLOYMENT_TARGET 13.3 CACHE STRING "")
project(ekido_mac_engine CXX C)

include(FetchContent)
set(BUILD_SHARED_LIBS OFF)
foreach(part COMMON TESTS TOOLS EXAMPLES SERVER APP UI)
  set(LLAMA_BUILD_${part} OFF CACHE BOOL "" FORCE)
endforeach()
set(GGML_NATIVE OFF CACHE BOOL "" FORCE)
set(GGML_OPENMP OFF CACHE BOOL "" FORCE)
set(GGML_LLAMAFILE OFF CACHE BOOL "" FORCE)
set(GGML_METAL ON CACHE BOOL "" FORCE)
# The shaders go inside the binary, so it runs away from its build folder.
set(GGML_METAL_EMBED_LIBRARY ON CACHE BOOL "" FORCE)
# The same llama.cpp version as android/engine and windows/engine.
FetchContent_Declare(llama GIT_REPOSITORY https://github.com/ggml-org/llama.cpp GIT_TAG b1b770d90d94cad9e9ea5b993bdbc383a522fb28)
FetchContent_MakeAvailable(llama)

add_executable(ekido-engine ../../windows/engine/main.cpp)
target_link_libraries(ekido-engine PRIVATE llama)
set_target_properties(ekido-engine PROPERTIES CXX_STANDARD 20 CXX_STANDARD_REQUIRED ON)
