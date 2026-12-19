!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "x64.nsh"

!ifndef APP_VERSION
  !error "APP_VERSION is required"
!endif
!ifndef SOURCE_EXE
  !error "SOURCE_EXE is required"
!endif
!ifndef SOURCE_CLI
  !error "SOURCE_CLI is required"
!endif
!ifndef SOURCE_SHELL
  !error "SOURCE_SHELL is required"
!endif
!ifndef OUTPUT_DIR
  !error "OUTPUT_DIR is required"
!endif
!ifndef PROJECT_ROOT
  !error "PROJECT_ROOT is required"
!endif
!ifndef BUNDLE_SUFFIX
  !define BUNDLE_SUFFIX ""
!endif

!ifndef HWND_BROADCAST
  !define HWND_BROADCAST 0xFFFF
!endif
!ifndef WM_SETTINGCHANGE
  !define WM_SETTINGCHANGE 0x001A
!endif

Unicode true
Name "RShell ${APP_VERSION}"
VIProductVersion "${APP_VERSION}.0"
VIAddVersionKey "ProductName" "RShell"
VIAddVersionKey "ProductVersion" "${APP_VERSION}"
VIAddVersionKey "FileVersion" "${APP_VERSION}"
VIAddVersionKey "FileDescription" "RShell Windows x64 安装程序"
VIAddVersionKey "LegalCopyright" ""
OutFile "${OUTPUT_DIR}\RShell-${APP_VERSION}-windows-x64${BUNDLE_SUFFIX}-setup.exe"
InstallDir "$LOCALAPPDATA\Programs\RShell"
InstallDirRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RShell" "InstallLocation"
RequestExecutionLevel user
SetCompressor /SOLID lzma
Icon "${PROJECT_ROOT}\crates\rshell-app\assets\rshell-icon.ico"
UninstallIcon "${PROJECT_ROOT}\crates\rshell-app\assets\rshell-icon.ico"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "RShell 仅支持 Windows x64。"
    Abort
  ${EndIf}
  Call CloseRunningRShellForInstall
FunctionEnd

Function un.onInit
  Call un.CloseRunningRShellForUninstall
FunctionEnd

; 读取当前用户 PATH 到 $R0（ReadRegStr 读出未展开的原始内容，保留 %变量% 引用）
Function ReadUserPath
  ClearErrors
  ReadRegStr $R0 HKCU "Environment" "Path"
  ${If} ${Errors}
    StrCpy $R0 ""
  ${EndIf}
FunctionEnd

; $R0 为 ';'-分隔的 PATH，$R1 为目标目录；结果 $R2 为 "1"/"0"。
; 比较大小写不敏感，忽略条目结尾的反斜杠。
Function PathContainsDir
  StrCpy $R2 "0"
  normalize_dir:
  StrCpy $R3 $R1 1 -1
  ${If} $R3 == "\"
    StrCpy $R1 $R1 -1
    Goto normalize_dir
  ${EndIf}
  StrCpy $R4 "$R0;"
  StrCpy $R5 0
  StrCpy $R6 ""
  token_loop:
  StrCpy $R7 $R4 1 $R5
  ${If} $R7 == ""
    Goto contains_done
  ${EndIf}
  ${If} $R7 == ";"
    Goto token_end
  ${EndIf}
  StrCpy $R6 "$R6$R7"
  IntOp $R5 $R5 + 1
  Goto token_loop
  token_end:
  trim_token:
  StrCpy $R7 $R6 1 -1
  ${If} $R7 == "\"
    StrCpy $R6 $R6 -1
    Goto trim_token
  ${EndIf}
  ${If} $R6 == $R1
    StrCpy $R2 "1"
    Goto contains_done
  ${EndIf}
  StrCpy $R6 ""
  IntOp $R5 $R5 + 1
  Goto token_loop
  contains_done:
FunctionEnd

; 把 $INSTDIR 追加到用户 PATH（已存在则不重复），随后广播环境变量变更
Function AddInstallDirToUserPath
  Call ReadUserPath
  StrCpy $R1 "$INSTDIR"
  Call PathContainsDir
  ${If} $R2 == "0"
    ${If} $R0 == ""
      StrCpy $R0 "$R1"
    ${Else}
      StrCpy $R0 "$R0;$R1"
    ${EndIf}
    WriteRegExpandStr HKCU "Environment" "Path" "$R0"
  ${EndIf}
  SendMessage ${HWND_BROADCAST} ${WM_SETTINGCHANGE} 0 "STR:Environment" /TIMEOUT=2000
FunctionEnd

; 卸载阶段：从用户 PATH 中移除 $INSTDIR 条目；结果为空则删除该值
Function un.RemoveInstallDirFromUserPath
  ClearErrors
  ReadRegStr $R0 HKCU "Environment" "Path"
  ${If} ${Errors}
    StrCpy $R0 ""
  ${EndIf}
  StrCpy $R1 "$INSTDIR"
  normalize_dir_un:
  StrCpy $R3 $R1 1 -1
  ${If} $R3 == "\"
    StrCpy $R1 $R1 -1
    Goto normalize_dir_un
  ${EndIf}
  StrCpy $R4 "$R0;"
  StrCpy $R5 0
  StrCpy $R6 ""
  StrCpy $R7 ""
  token_loop_un:
  StrCpy $R8 $R4 1 $R5
  ${If} $R8 == ""
    Goto rebuild_done
  ${EndIf}
  ${If} $R8 == ";"
    Goto token_end_un
  ${EndIf}
  StrCpy $R6 "$R6$R8"
  IntOp $R5 $R5 + 1
  Goto token_loop_un
  token_end_un:
  ${If} $R6 != ""
    StrCpy $R9 "$R6"
    trim_token_un:
    StrCpy $R8 $R9 1 -1
    ${If} $R8 == "\"
      StrCpy $R9 $R9 -1
      Goto trim_token_un
    ${EndIf}
    ${If} $R9 != $R1
      ${If} $R7 == ""
        StrCpy $R7 "$R6"
      ${Else}
        StrCpy $R7 "$R7;$R6"
      ${EndIf}
    ${EndIf}
    StrCpy $R6 ""
  ${EndIf}
  IntOp $R5 $R5 + 1
  Goto token_loop_un
  rebuild_done:
  ${If} $R7 == ""
    DeleteRegValue HKCU "Environment" "Path"
  ${Else}
    WriteRegExpandStr HKCU "Environment" "Path" "$R7"
  ${EndIf}
  SendMessage ${HWND_BROADCAST} ${WM_SETTINGCHANGE} 0 "STR:Environment" /TIMEOUT=2000
FunctionEnd

; 检测正在运行的 RShell 相关进程；若有则提示用户确认后再自动关闭并等待文件锁释放。
!macro CHECK_AND_CLOSE_RSHELL ACTION_LABEL
  StrCpy $R3 "0"
  nsExec::Exec '"$SYSDIR\cmd.exe" /C tasklist /FI "IMAGENAME eq rshell.exe" /NH 2>NUL | find /I "rshell.exe" >NUL'
  Pop $R0
  ${If} $R0 == 0
    StrCpy $R3 "1"
  ${EndIf}
  ${If} $R3 == "0"
    nsExec::Exec '"$SYSDIR\cmd.exe" /C tasklist /FI "IMAGENAME eq rshell-shell.exe" /NH 2>NUL | find /I "rshell-shell.exe" >NUL'
    Pop $R0
    ${If} $R0 == 0
      StrCpy $R3 "1"
    ${EndIf}
  ${EndIf}
  ${If} $R3 == "0"
    nsExec::Exec '"$SYSDIR\cmd.exe" /C tasklist /FI "IMAGENAME eq rshell-cli.exe" /NH 2>NUL | find /I "rshell-cli.exe" >NUL'
    Pop $R0
    ${If} $R0 == 0
      StrCpy $R3 "1"
    ${EndIf}
  ${EndIf}

  ${If} $R3 == "1"
    MessageBox MB_YESNO|MB_ICONSTOP "检测到 RShell 正在运行。$\r$\n$\r$\n点击“是”自动关闭正在运行的 RShell 并继续${ACTION_LABEL}，点击“否”取消${ACTION_LABEL}。" /SD IDYES IDYES +2
    Abort

    DetailPrint "正在关闭运行中的 RShell..."
    nsExec::Exec '"$SYSDIR\taskkill.exe" /IM rshell.exe'
    Pop $R0
    ${If} $R0 == 0
      Sleep 800
    ${EndIf}
    nsExec::Exec '"$SYSDIR\taskkill.exe" /F /T /IM rshell.exe'
    Pop $R0
    nsExec::Exec '"$SYSDIR\taskkill.exe" /F /IM rshell-shell.exe'
    Pop $R0
    nsExec::Exec '"$SYSDIR\taskkill.exe" /F /IM rshell-cli.exe'
    Pop $R0

    ${If} ${FileExists} "$INSTDIR\rshell.exe"
      StrCpy $R1 0
      ${DoWhile} $R1 < 20
        ClearErrors
        FileOpen $R2 "$INSTDIR\rshell.exe" a
        ${IfNot} ${Errors}
          FileClose $R2
          ${ExitDo}
        ${EndIf}
        Sleep 250
        IntOp $R1 $R1 + 1
      ${Loop}
    ${EndIf}
  ${EndIf}
!macroend

Function CloseRunningRShellForInstall
  !insertmacro CHECK_AND_CLOSE_RSHELL "安装"
FunctionEnd

Function un.CloseRunningRShellForUninstall
  !insertmacro CHECK_AND_CLOSE_RSHELL "卸载"
FunctionEnd

!macro IncludeOptionalDoc name
  !if /FileExists "${PROJECT_ROOT}\docs\${name}"
    SetOutPath "$INSTDIR\docs"
    File "${PROJECT_ROOT}\docs\${name}"
  !endif
!macroend

Section "RShell" Main
  SectionIn RO
  Call CloseRunningRShellForInstall
  ; Remove the 1.0.0 Inno installation before switching installer families.
  ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\{C929F176-53EA-4D38-A04E-59EE7DDA4264}_is1" "InstallLocation"
  ${If} $0 != ""
    IfFileExists "$0\unins000.exe" 0 done_inno
    ExecWait '"$0\unins000.exe" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART' $1
    ${If} $1 != 0
      MessageBox MB_ICONSTOP "旧版 RShell 卸载失败，请关闭程序后重试。"
      Abort
    ${EndIf}
  ${EndIf}
  done_inno:
  SetOutPath "$INSTDIR"
  File /oname=rshell.exe "${SOURCE_EXE}"
  File /oname=rshell-cli.exe "${SOURCE_CLI}"
  File /oname=rshell-shell.exe "${SOURCE_SHELL}"
!ifdef AGENT_SDK_DIR
  SetOutPath "$INSTDIR\agent-sdk"
  File /r "${AGENT_SDK_DIR}\*"
!endif
  SetOutPath "$INSTDIR"
  File "${PROJECT_ROOT}\README.md"
  File "${PROJECT_ROOT}\LICENSE"
  !insertmacro IncludeOptionalDoc "LOCAL_TESTING.md"
  !insertmacro IncludeOptionalDoc "AGENT_COMPONENT.md"
  !insertmacro IncludeOptionalDoc "SHORTCUTS.md"
  !insertmacro IncludeOptionalDoc "TUNNELS.md"
  !insertmacro IncludeOptionalDoc "CLI.md"
  !insertmacro IncludeOptionalDoc "MCP连接方案.md"
  !insertmacro IncludeOptionalDoc "SESSION_TREE.md"
  !insertmacro IncludeOptionalDoc "STATUS.md"
  SetOutPath "$INSTDIR\licenses"
  File /oname=Geist-OFL.txt "${PROJECT_ROOT}\crates\rshell-app\assets\fonts\LICENSE.txt"
  File /oname=Lucide.txt "${PROJECT_ROOT}\crates\rshell-app\assets\lucide\LICENSE"
  File "${PROJECT_ROOT}\crates\rshell-app\assets\licenses\rubash-MIT.txt"
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateDirectory "$SMPROGRAMS\RShell"
  CreateShortcut "$SMPROGRAMS\RShell\RShell.lnk" "$INSTDIR\rshell.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RShell" "DisplayName" "RShell ${APP_VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RShell" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RShell" "DisplayIcon" "$INSTDIR\rshell.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RShell" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RShell" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RShell" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RShell" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RShell" "NoRepair" 1
SectionEnd

Section /o "桌面快捷方式" Desktop
  CreateShortcut "$DESKTOP\RShell.lnk" "$INSTDIR\rshell.exe"
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RShell" "DesktopShortcut" 1
SectionEnd

; 默认勾选；把安装目录加入用户 PATH，使命令行可直接运行 rshell-cli。
Section "加入用户 PATH（命令行工具）" CliPath
  Call AddInstallDirToUserPath
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RShell" "CliPathEntry" 1
SectionEnd

Section "Uninstall"
  Call un.CloseRunningRShellForUninstall
  StrCpy $0 0
  ClearErrors
  ReadRegDWORD $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RShell" "CliPathEntry"
  ${If} $0 == 1
    Call un.RemoveInstallDirFromUserPath
  ${EndIf}
  ReadRegDWORD $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RShell" "DesktopShortcut"
  ${If} $0 == 1
    Delete "$DESKTOP\RShell.lnk"
  ${EndIf}
  Delete "$SMPROGRAMS\RShell\RShell.lnk"
  RMDir "$SMPROGRAMS\RShell"
  Delete "$INSTDIR\rshell.exe"
  Delete "$INSTDIR\rshell-cli.exe"
  Delete "$INSTDIR\rshell-shell.exe"
  RMDir /r "$INSTDIR\agent-sdk"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\docs\STATUS.md"
  Delete "$INSTDIR\docs\LOCAL_TESTING.md"
  Delete "$INSTDIR\docs\AGENT_COMPONENT.md"
  Delete "$INSTDIR\docs\SHORTCUTS.md"
  Delete "$INSTDIR\docs\TUNNELS.md"
  Delete "$INSTDIR\docs\CLI.md"
  Delete "$INSTDIR\docs\MCP连接方案.md"
  Delete "$INSTDIR\docs\SESSION_TREE.md"
  RMDir "$INSTDIR\docs"
  Delete "$INSTDIR\licenses\Geist-OFL.txt"
  Delete "$INSTDIR\licenses\Lucide.txt"
  Delete "$INSTDIR\licenses\rubash-MIT.txt"
  RMDir "$INSTDIR\licenses"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RShell"
SectionEnd
