@echo off
setlocal
set "src=%~dp0..\app\src\video\nvenc.c"
set "testsrc=%~dp0nvenc-failures.c"
call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" || exit /b 1
cd /d "%TEMP%\opencode" || exit /b 1
if not exist nvEncodeAPI.h curl.exe -fsSL https://raw.githubusercontent.com/FFmpeg/nv-codec-headers/n13.0.19.0/include/ffnvcodec/nvEncodeAPI.h -o nvEncodeAPI.h
powershell -NoProfile -Command "if((Get-FileHash nvEncodeAPI.h).Hash -ne '4FE4094541EF0F8A13249D97A8692DC5F835A6E9DD42EEADB3E2F7321D54DC7E'){exit 1}" || exit /b 1
cl /nologo /std:c11 /I. "%testsrc%" /Fe:nvenc-failures.exe || exit /b 1
nvenc-failures.exe || exit /b 1
cl /nologo /std:c11 /O2 /LD /I. "%src%" /Fe:keep-nv13.dll
