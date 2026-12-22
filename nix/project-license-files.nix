{ src, destination }:
let
  sourceFile = import ./source-file.nix src;
in ''
  mkdir -p "${destination}"
  cp ${sourceFile "LICENSE"} "${destination}/LICENSE"
  cp ${sourceFile "LICENSE-MIT"} "${destination}/LICENSE-MIT"
  cp ${sourceFile "NOTICE"} "${destination}/NOTICE"
  cp ${sourceFile "apps/web/LICENSE-Codeman"} "${destination}/LICENSE-Codeman"
  cp ${sourceFile "THIRD_PARTY_NOTICES.md"} "${destination}/THIRD_PARTY_NOTICES.md"
''
