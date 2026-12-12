@echo off

setlocal EnableDelayedExpansion

set "MODE=%~1"
if "%MODE%"=="" set "MODE=Silent"

set "PLAN=31693169-3169-3169-3169-316931693169"
set "T_ULT=e9a42b02-d5df-448d-aa00-03f14749eb61"
set "T_HIP=8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c"
set "T_BAL=381b4222-f694-41f0-9685-ff5bb260df2e"

set "LOGDIR=%SystemRoot%\service-backups"
if not exist "%LOGDIR%" mkdir "%LOGDIR%" >nul 2>&1
set "LOG=%LOGDIR%\XOS-PowerPlan.log"

call :ActiveGuid
if /i "!AG!"=="%PLAN%" (
    powercfg /setactive %T_HIP% >nul 2>&1
    call :ActiveGuid
    if /i "!AG!"=="%PLAN%" powercfg /setactive %T_BAL% >nul 2>&1
)
powercfg /delete %PLAN% >nul 2>&1

set "MADE="
for %%T in ("%T_ULT%" "%T_HIP%" "%T_BAL%") do (
    if not defined MADE (
        powercfg /duplicatescheme %%~T %PLAN% >nul 2>&1
        powercfg /list 2>nul | findstr /i "%PLAN%" >nul 2>&1
        if !errorlevel! equ 0 set "MADE=%%~T"
    )
)
if not defined MADE (
    call :ActiveGuid
    if defined AG (
        powercfg /duplicatescheme !AG! %PLAN% >nul 2>&1
        powercfg /list 2>nul | findstr /i "%PLAN%" >nul 2>&1
        if !errorlevel! equ 0 set "MADE=active plan !AG!"
    )
)

set /a APPLIED=0
set /a SKIPPED=0

call :Set 0012ee47-9041-4b5d-9b77-535fba8b1442 6738e2c4-e8a5-4a42-b16a-e040e769756e 0 0
call :Set 0012ee47-9041-4b5d-9b77-535fba8b1442 d3d55efd-c1ff-424e-9dc3-441be7833010 0 0
call :Set 0012ee47-9041-4b5d-9b77-535fba8b1442 d639518a-e56d-4345-8af2-b9f32fb26109 0 0
call :Set 0d7dbae2-4294-402a-ba8e-26777e8488cd 309dce9b-bef4-4119-9921-a851fb12f0f4 1 1
call :Set 0e796bdb-100d-47d6-a2d5-f7d2daa51f51 0e796bdb-100d-47d6-a2d5-f7d2daa51f51 0 0
call :Set 238c9fa8-0aad-41ed-83f4-97be242c8f20 1a34bdc3-7e6b-442e-a9d0-64b6ef378e84 1 1
call :Set 238c9fa8-0aad-41ed-83f4-97be242c8f20 25dfa149-5dd1-4736-b5ab-e8a37b5b8187 0 0
call :Set 238c9fa8-0aad-41ed-83f4-97be242c8f20 7bc4a2f9-d8fc-4469-b07b-33eb785aaca0 0 0
call :Set 238c9fa8-0aad-41ed-83f4-97be242c8f20 94ac6d29-73ce-41a6-809f-6363ba21b47e 0 0
call :Set 238c9fa8-0aad-41ed-83f4-97be242c8f20 a4b195f5-8225-47d8-8012-9d41369786e2 0 0
call :Set 238c9fa8-0aad-41ed-83f4-97be242c8f20 abfc2519-3608-4c2a-94ea-171b0ed546ab 0 1
call :Set 238c9fa8-0aad-41ed-83f4-97be242c8f20 bd3b718a-0680-4d9d-8ab2-e1d2b4ac806d 0 0
call :Set 245d8541-3943-4422-b025-13a784f679b7 245d8541-3943-4422-b025-13a784f679b7 1 1
call :Set 2a737441-1930-4402-8d77-b2bebba308a3 48e6b7a6-50f5-4782-a5d4-53bb8f07e226 0 0
call :Set 2a737441-1930-4402-8d77-b2bebba308a3 498c044a-201b-4631-a522-5c744ed4e678 1 1
call :Set 2a737441-1930-4402-8d77-b2bebba308a3 d4e98f31-5ffe-4ce1-be31-1b38b384c009 0 0
call :Set 2e601130-5351-4d9d-8e04-252966bad054 d502f7ee-1dc7-4efd-a55d-f04b6f5c0545 0 1
call :Set 48672f38-7a9a-4bb2-8bf8-3d85be19de4e 2bfc24f9-5ea2-4801-8213-3dbae01aa39d 3 0
call :Set 48672f38-7a9a-4bb2-8bf8-3d85be19de4e 73cde64d-d720-4bb2-a860-c755afe77ef2 10000 10000
call :Set 4f971e89-eebd-4455-a8de-9e59040e7347 5ca83367-6e45-459f-a27b-476b1d01c936 0 0
call :Set 4f971e89-eebd-4455-a8de-9e59040e7347 96996bc0-ad50-47ec-923b-6f41874dd9eb 0 0
call :Set 4f971e89-eebd-4455-a8de-9e59040e7347 a7066653-8d6c-40a8-910e-a1f54b84c7e5 2 0
call :Set 501a4d13-42af-4429-9fd1-a8218c268e20 ee12f906-d277-404b-b6da-e5fa1a576df5 0 0
call :Set 54533251-82be-4824-96c1-47b60b740d00 3b04d4fd-1cc7-4f23-ab1c-d1337819c4bb 1 0
call :Set 54533251-82be-4824-96c1-47b60b740d00 40fbefc7-2e9d-4d25-a185-0cfd8574bac6 2 2
call :Set 54533251-82be-4824-96c1-47b60b740d00 465e1f50-b610-473a-ab58-00d1077dc418 2 3
call :Set 54533251-82be-4824-96c1-47b60b740d00 4b92d758-5a24-4851-a470-815d78aee119 100 40
call :Set 54533251-82be-4824-96c1-47b60b740d00 5d76a2ca-e8c0-402f-a133-2158492d58ad 0 0
call :Set 54533251-82be-4824-96c1-47b60b740d00 7b224883-b3cc-4d79-819f-8374152cbe7c 100 60
call :Set 54533251-82be-4824-96c1-47b60b740d00 7f2f5cfa-f10c-4823-b5e1-e93ae85f46b5 0 0
call :Set 54533251-82be-4824-96c1-47b60b740d00 93b8b6dc-0698-4d1c-9ee4-0644e900c85d 5 5
call :Set 54533251-82be-4824-96c1-47b60b740d00 c7be0679-2817-4d69-9d02-519a537ed0c6 2 0
call :Set 68afb2d9-ee95-47a8-8f50-4115088073b1 68afb2d9-ee95-47a8-8f50-4115088073b1 1 1
call :Set 7516b95f-f776-4464-8c53-06167f40cc99 3c0bc021-c8a8-4e07-a973-6b14cbcb2b7e 0 0
call :Set 7516b95f-f776-4464-8c53-06167f40cc99 a9ceb8da-cd46-44fb-a98b-02af69de4623 0 0
call :Set 7516b95f-f776-4464-8c53-06167f40cc99 aded5e82-b909-4619-9949-f5d71dac0bcb 100 2
call :Set de830923-a562-41af-a086-e3a2c6bad2da 5c5bb349-ad29-4ee2-9d0b-2b25270f7a81 0 0
call :Set e276e160-7cb0-43c6-b20b-73f5dce39954 a1662ab2-9d34-4e53-ba8b-2639b9e20857 3 0
call :Set e73a048d-bf27-4f12-9731-8b2076e8891f 5dbb7c9f-38e9-40d2-9749-4f8a0e9f640f 0 0
call :Set e73a048d-bf27-4f12-9731-8b2076e8891f 637ea02f-bbcb-4015-8e2c-a1c7b9c0b546 0 1
call :Set e73a048d-bf27-4f12-9731-8b2076e8891f bcded951-187b-4d05-bccc-f7e51960c258 0 0

powercfg /setactive %PLAN% >nul 2>&1

set "PLANKEY=HKLM\SYSTEM\CurrentControlSet\Control\Power\User\PowerSchemes\%PLAN%"
set "TI=%~dp0XSudo.exe"
if exist "%TI%" (
    "%TI%" --TrustedInstaller --NoLogo reg.exe add "%PLANKEY%" /v FriendlyName /t REG_SZ /d "imribiy Power Plan" /f >nul 2>&1
    "%TI%" --TrustedInstaller --NoLogo reg.exe add "%PLANKEY%" /v Description /t REG_SZ /d "dsc.gg/xos" /f >nul 2>&1
)

set "ACTIVE=no"
powercfg /getactivescheme 2>nul | findstr /i "%PLAN%" >nul 2>&1
if !errorlevel! equ 0 set "ACTIVE=yes"
set "NAMED=no"
reg query "%PLANKEY%" /v FriendlyName 2>nul | findstr /i "imribiy" >nul 2>&1
if !errorlevel! equ 0 set "NAMED=yes"

>> "%LOG%" echo [%DATE% %TIME%] XOS power plan: template=!MADE! applied=!APPLIED! skipped=!SKIPPED! active=!ACTIVE! named=!NAMED!
exit /b 0

:Set
powercfg /setacvalueindex %PLAN% %1 %2 %3 >nul 2>&1
if !errorlevel! equ 0 (
    set /a APPLIED+=1
) else (
    set /a SKIPPED+=1
    if /i "%MODE%"=="PowerPlan" >> "%LOG%" echo [%DATE% %TIME%] skipped AC %2
)
powercfg /setdcvalueindex %PLAN% %1 %2 %4 >nul 2>&1
if !errorlevel! equ 0 (
    set /a APPLIED+=1
) else (
    set /a SKIPPED+=1
    if /i "%MODE%"=="PowerPlan" >> "%LOG%" echo [%DATE% %TIME%] skipped DC %2
)
exit /b 0

:ActiveGuid
set "AG="
for /f %%G in ('powershell -NoProfile -NonInteractive -Command "[regex]::Match(((powercfg /getactivescheme) -join ' '), '[0-9a-fA-F]{8}(-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}').Value"') do set "AG=%%G"
exit /b 0
