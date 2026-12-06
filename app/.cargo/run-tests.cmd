@echo off
setlocal DisableDelayedExpansion

rem Testes e benchmarks do Cargo terminam com um hash de 16 digitos hexadecimais.
set "name=%~n1"
if not "%name:~-17,1%"=="-" goto run_original
for /f "eol=| delims=0123456789abcdefABCDEF" %%H in ("%name:~-16%") do goto run_original

"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy RemoteSigned -File "%~dp0run-tests.ps1" %*
exit /b %errorlevel%

:run_original
%*
exit /b %errorlevel%
