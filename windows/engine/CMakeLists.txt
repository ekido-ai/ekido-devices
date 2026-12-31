cmake_minimum_required(VERSION 3.22)
project(ekido_windows_engine CXX C)

# Match static CRT across llama.cpp, ggml, and ekido-engine so clean PCs need no VC++ redistributable.
set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>")

# Same pinned llama.cpp commit as android/engine/CMakeLists.txt.
# For an offline copy: -DFETCHCONTENT_SOURCE_DIR_LLAMA=<folder>.
include(FetchContent)
set(BUILD_SHARED_LIBS OFF)
foreach(part COMMON TESTS TOOLS EXAMPLES SERVER APP UI)
  set(LLAMA_BUILD_${part} OFF CACHE BOOL "" FORCE)
endforeach()
set(GGML_NATIVE OFF CACHE BOOL "" FORCE)
set(GGML_OPENMP OFF CACHE BOOL "" FORCE)
set(GGML_LLAMAFILE OFF CACHE BOOL "" FORCE)
FetchContent_Declare(
  llama
  GIT_REPOSITORY https://github.com/ggml-org/llama.cpp
  GIT_TAG b1b770d90d94cad9e9ea5b993bdbc383a522fb28
)
FetchContent_MakeAvailable(llama)

add_executable(ekido-engine main.cpp)
target_link_libraries(ekido-engine PRIVATE llama)
set_target_properties(ekido-engine PROPERTIES CXX_STANDARD 20 CXX_STANDARD_REQUIRED ON)
if(MSVC)
  target_compile_options(ekido-engine PRIVATE /utf-8 /O2)
endif()
