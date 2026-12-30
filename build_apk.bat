@echo off
rem ============================================================================
rem  PhoneLink - build the Android (phone) side
rem
rem    1. bump the version if any source changed (and sync both sides)
rem    2. compile the java sources
rem    3. compile the resources (aapt) and generate R.java
rem    4. dex the classes (d8)
rem    5. package the apk, align it and sign it
rem
rem  Requires: a JDK (JAVA_HOME) and android_sdk/ next to this script.
rem  Usage:  build_apk.bat            (normal build)
rem          build_apk.bat --no-bump  (skip the version bump)
rem ============================================================================
setlocal enabledelayedexpansion
chcp 65001 >nul
cd /d "%~dp0"

set "ROOT=%~dp0"
set "APP=%ROOT%android_app"
set "SDK=%ROOT%android_sdk"
set "BT=%SDK%\android-14"
set "ANDROID_JAR=%SDK%\android-34\android.jar"
rem d8 8.2 (shipped in android-14) crashes with an NPE on classes produced
rem by a modern javac. The standalone r8-8.5.35.jar in the sdk handles them.
set "R8_JAR=%SDK%\r8-8.5.35.jar"

if not exist "%JAVA_HOME%\bin\javac.exe" (
  echo [error] JAVA_HOME is not set to a JDK
  echo         set JAVA_HOME="G:\Program Files\jdk-25" and retry
  exit /b 1
)
set "PATH=%JAVA_HOME%\bin;%PATH%"

echo ====================================================
echo  PhoneLink APK build
echo  JAVA_HOME = %JAVA_HOME%
echo ====================================================

rem --- 1. version ------------------------------------------------------------
if /i "%~1"=="--no-bump" (
  echo [1/5] version: skipped (--no-bump)
) else (
  echo [1/5] version: checking for changes...
  call python "%ROOT%bump_version.py"
  if errorlevel 1 (
    echo [1/5] version: FAILED - aborting
    exit /b 1
  )
)

rem --- 2. resources + R.java -------------------------------------------------
rem R.java has to exist BEFORE the java sources are compiled, because they
rem reference R.drawable.* / R.mipmap.*.
echo.
echo [2/5] compiling resources...
if exist "%APP%\gen" rmdir /s /q "%APP%\gen"
mkdir "%APP%\gen"
call "%BT%\aapt.exe" package -f -m -J "%APP%\gen" -M "%APP%\AndroidManifest.xml" ^
  -S "%APP%\res" -I "%ANDROID_JAR%" -F "%APP%\base.apk"
if errorlevel 1 (
  echo [2/5] aapt FAILED
  exit /b 1
)

rem --- 3. compile the java sources -------------------------------------------
echo.
echo [3/5] compiling java...
if exist "%APP%\classes" rmdir /s /q "%APP%\classes"
mkdir "%APP%\classes"
rem javac has no glob support on the command line and the paths contain
rem spaces, so use an argument file (javac reads @file natively).
rem Backslashes must be forward slashes inside an argfile - javac treats
rem a backslash as an escape character.
set "ARGFILE=%APP%\javac_sources.txt"
if exist "%ARGFILE%" del "%ARGFILE%"
for %%f in ("%APP%\java\com\workbuddy\droidserver\*.java") do (
  set "P=%%f"
  set "P=!P:\=/!"
  echo "!P!">>"%ARGFILE%"
)
for %%f in ("%APP%\gen\com\workbuddy\droidserver\R.java") do (
  set "P=%%f"
  set "P=!P:\=/!"
  echo "!P!">>"%ARGFILE%"
)
call javac -encoding UTF-8 --release 8 -classpath "%ANDROID_JAR%" ^
  -d "%APP%\classes" "@%ARGFILE%" 2>&1
if errorlevel 1 (
  echo [3/5] javac FAILED
  exit /b 1
)

rem --- 4. dex ----------------------------------------------------------------
echo.
echo [4/5] dexing...
if exist "%APP%\dexout" rmdir /s /q "%APP%\dexout"
mkdir "%APP%\dexout"
rem Passing dozens of class paths on the command line is fragile on Windows
rem (cmd quoting + the 8191 char limit), and d8 (r8 8.2) no longer supports
rem @argfile. Packaging the classes into a jar first sidesteps both: d8
rem takes a jar as an input just fine.
if exist "%APP%\classes.jar" del "%APP%\classes.jar"
pushd "%APP%\classes"
call "%JAVA_HOME%\bin\jar.exe" cf "%APP%\classes.jar" com
set "JARERR=%ERRORLEVEL%"
popd
if not "%JARERR%"=="0" (
  echo [4/5] jar FAILED
  exit /b 1
)
call "%JAVA_HOME%\bin\java.exe" -Xmx1024M -cp "%R8_JAR%" com.android.tools.r8.D8 ^
  --lib "%ANDROID_JAR%" --min-api 21 --output "%APP%\dexout" "%APP%\classes.jar"
if errorlevel 1 (
  echo [4/5] d8 FAILED
  exit /b 1
)

rem --- 5. package + align + sign ---------------------------------------------
echo.
echo [5/5] packaging...
rem aapt add stores the entry under the path you give it, so it has to be
rem run from inside the dex folder - otherwise the apk ends up with an entry
rem named "C:/Users/.../dexout/classes.dex" instead of "classes.dex".
pushd "%APP%\dexout"
call "%BT%\aapt.exe" add "%APP%\base.apk" classes.dex
set "AAPTERR=%ERRORLEVEL%"
popd
if not "%AAPTERR%"=="0" (
  echo [5/5] aapt add classes.dex FAILED
  exit /b 1
)
rem The Rust JNI engine must be packaged too - aapt package rebuilds base.apk
rem from scratch and drops lib/arm64-v8a/libphonelink_engine.so otherwise.
set "ENGINE_SO=%APP%\engine\target\aarch64-linux-android\release\libphonelink_engine.so"
if not exist "%ENGINE_SO%" (
  echo [5/5] native engine not found: %ENGINE_SO%
  exit /b 1
)
if not exist "%APP%\dexout\lib\arm64-v8a" mkdir "%APP%\dexout\lib\arm64-v8a"
copy /y "%ENGINE_SO%" "%APP%\dexout\lib\arm64-v8a\libphonelink_engine.so" >nul
pushd "%APP%\dexout"
call "%BT%\aapt.exe" add "%APP%\base.apk" lib/arm64-v8a/libphonelink_engine.so
set "AAPTERR=%ERRORLEVEL%"
popd
if not "%AAPTERR%"=="0" (
  echo [5/5] aapt add native engine FAILED
  exit /b 1
)
call "%BT%\zipalign.exe" -f 4 "%APP%\base.apk" "%APP%\aligned.apk"
if errorlevel 1 (
  echo [5/5] zipalign FAILED
  exit /b 1
)
if exist "%APP%\PhoneLink.apk" del "%APP%\PhoneLink.apk"
rem Signing key is NEVER committed to git. Use ANDROID_KEYSTORE /
rem ANDROID_KEYSTORE_PASS / ANDROID_KEY_ALIAS to point at your own key,
rem otherwise a local debug keystore is generated next to this script.
if "%ANDROID_KEYSTORE%"=="" set "ANDROID_KEYSTORE=%APP%\debug.keystore"
if "%ANDROID_KEYSTORE_PASS%"=="" set "ANDROID_KEYSTORE_PASS=android"
if "%ANDROID_KEY_ALIAS%"=="" set "ANDROID_KEY_ALIAS=droidserver"
if not exist "%ANDROID_KEYSTORE%" (
  echo [5/5] no signing keystore found, generating local key: %ANDROID_KEYSTORE%
  call "%JAVA_HOME%\bin\keytool.exe" -genkeypair -v ^
    -keystore "%ANDROID_KEYSTORE%" -alias "%ANDROID_KEY_ALIAS%" ^
    -storepass "%ANDROID_KEYSTORE_PASS%" -keypass "%ANDROID_KEYSTORE_PASS%" ^
    -keyalg RSA -keysize 2048 -validity 10000 ^
    -dname "CN=DroidServer Debug, O=WorkBuddy, C=CN"
  if errorlevel 1 (
    echo [5/5] keytool FAILED
    exit /b 1
  )
  echo [WARNING] Keep this keystore safe! Losing it breaks in-app update compatibility.
)
call "%BT%\apksigner.bat" sign --ks "%ANDROID_KEYSTORE%" --ks-pass pass:%ANDROID_KEYSTORE_PASS% ^
  --key-pass pass:%ANDROID_KEYSTORE_PASS% --ks-key-alias %ANDROID_KEY_ALIAS% ^
  --out "%APP%\PhoneLink.apk" "%APP%\aligned.apk"
if errorlevel 1 (
  echo [5/5] apksigner FAILED
  exit /b 1
)
call "%BT%\apksigner.bat" verify "%APP%\PhoneLink.apk"
if errorlevel 1 (
  echo [5/5] signature verification FAILED
  exit /b 1
)

echo.
echo ====================================================
echo  APK OK
for /f "usebackq delims=" %%v in ("%ROOT%VERSION") do echo  version: %%v
echo  apk    : %APP%\PhoneLink.apk
echo ====================================================
endlocal
