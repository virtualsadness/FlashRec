; Raccourci « Rec - FlashRec » dans le menu Démarrer : Windows + « rec » lance FlashRec.
!macro NSIS_HOOK_POSTINSTALL
  CreateShortcut "$SMPROGRAMS\Rec - FlashRec.lnk" "$INSTDIR\${MAINBINARYNAME}.exe" "" "$INSTDIR\${MAINBINARYNAME}.exe" 0
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  Delete "$SMPROGRAMS\Rec - FlashRec.lnk"
!macroend
