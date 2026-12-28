@echo off
rem Tests everything, builds the program, and packs it with ffmpeg into one installer: dist\RecorderSetup.exe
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
"%CARGO_TARGET_DIR%\release\installer.exe" --pack dist\RecorderSetup.exe "%CARGO_TARGET_DIR%\release\recorder.exe" vendor\ffmpeg\ffmpeg.exe vendor\ffmpeg\ffmpeg-LICENSE.txt vendor\ffmpeg\ffmpeg-README.txt || exit /b 1
echo Done: %~dp0dist\RecorderSetup.exe
