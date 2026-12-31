@echo off
rem Tests everything, builds the program, and packs it with ffmpeg into one installer: dist\ODSSetup.exe
setlocal
cd /d "%~dp0"
if not defined CARGO_TARGET_DIR set "CARGO_TARGET_DIR=%~dp0target"
if not exist vendor\ffmpeg\ffmpeg.exe (
    echo vendor\ffmpeg\ffmpeg.exe is missing. See README.md.
    exit /b 1
)
cargo test --workspace || exit /b 1
cargo build --release --workspace || exit /b 1
if not exist dist mkdir dist
"%CARGO_TARGET_DIR%\release\installer.exe" --pack dist\ODSSetup.exe "%CARGO_TARGET_DIR%\release\ods.exe" vendor\ffmpeg\ffmpeg.exe vendor\ffmpeg\ffmpeg-LICENSE.txt vendor\ffmpeg\ffmpeg-README.txt || exit /b 1
rem Versions up to 1.8.0 look for their update under this name.
copy /y dist\ODSSetup.exe dist\RecorderSetup.exe >nul || exit /b 1
echo Done: %~dp0dist\ODSSetup.exe
