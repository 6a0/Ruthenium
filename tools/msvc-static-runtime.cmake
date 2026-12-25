# Read by CMake when a build script runs it for Windows (.cargo/config.toml names this file).
#
# The Rust side links the C runtime statically there. CMake chooses the runtime of what it
# builds (SDL) by itself, the DLL one unless told, whatever flags cc hands it, and SDL then
# asks for VCRUNTIME140.dll. It is the release runtime in debug builds too, as in Rust's.
set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded")
