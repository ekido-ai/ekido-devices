// Only for the test on Linux, where there is no phone log.
#pragma once
#define ANDROID_LOG_INFO 4
template <typename... T>
int __android_log_print(int, const char*, const char*, T...) { return 0; }
