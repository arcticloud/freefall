# Heffy

[English](../../README.md) · [Русский](README.ru.md) · [Español](README.es.md) · [Português (Brasil)](README.pt-BR.md) · [Deutsch](README.de.md) · [Français](README.fr.md) · [简体中文](README.zh-CN.md) · [日本語](README.ja.md) · **한국어** · [हिन्दी](README.hi.md) · [العربية](README.ar.md)

> 이 문서는 커밋 4f0ff43 시점의 영어 README를 번역한 것으로, 두 문서의 내용이 다르면 영어 문서가 맞습니다.

Heffy는 Windows용 음성·화면 어시스턴트입니다. Ctrl+Space를 누른 채로 원하는 일을 말하면 Heffy가 화면에서 그 일을 해 줍니다. 버튼을 찾아 클릭하고, 텍스트를 입력하고, 페이지를 스크롤합니다. 메시지 보내기, 파일 삭제, 결제처럼 되돌릴 수 없는 일을 하기 전에는 먼저 멈추고 사용자에게 물어봅니다.

MIT 라이선스로 공개된 무료 오픈 소스입니다. 자세한 내용은 [heffy.dev](https://heffy.dev)에서 볼 수 있습니다.

![Heffy — talk to your PC, and it clicks for you](../../docs/assets/heffy-product.png)

## 누구를 위한 앱인가요

Heffy는 하루 종일 Windows 앱에서 일하면서, 창 다섯 개를 클릭해 다니는 대신 "내 최근 청구서를 열어서 Anna에게 보내 줘"라고 말하고 싶은 사람을 위한 앱입니다. 손이 바쁠 때, 마우스를 쓰기 어려울 때, 혹은 어떤 설정이 어디 있는지 몰라서 누가 알려 줬으면 할 때도 도움이 됩니다. Guide(가이드) 모드에서는 아무 작업도 하지 않습니다. 화면에서 올바른 위치를 가리키며 설명만 하고, 클릭은 사용자가 직접 합니다.

## 설치

Windows 10 또는 11, 64 비트 PC가 필요합니다. [릴리스 페이지](https://github.com/arcticloud/heffy/releases)에서 `Heffy-windows-x64.msi`를 내려받아 실행하세요. 설치 파일에는 Heffy의 두뇌(brain)를 실행하는 Python까지 필요한 것이 모두 들어 있으므로, 따로 설치할 것은 없습니다.

설치 파일은 아직 서명되지 않았기 때문에 실행하기 전에 Windows SmartScreen이 경고를 표시합니다. **More info**(추가 정보)를 누르고 **Run anyway**(실행)를 누르기 전에, 이 파일이 저희 릴리스에서 빌드한 파일이 맞는지 확인하세요. 같은 릴리스에서 `SHA256SUMS`를 같은 폴더에 내려받은 다음, 그 폴더에서 PowerShell로 다음을 실행합니다.

```powershell
$f = "Heffy-windows-x64.msi"   # the file you downloaded
$line = @(Select-String -LiteralPath .\SHA256SUMS -SimpleMatch "  $f")
$hash = if (Test-Path -LiteralPath $f) { (Get-FileHash -LiteralPath $f -Algorithm SHA256).Hash }
if ($hash -and $line.Count -eq 1 -and $line[0].Line.Split(" ")[0] -eq $hash) { "OK: matches SHA256SUMS" } else { "STOP: does not match, do not run it" }
```

두 파일 모두 같은 페이지에서 받기 때문에, 이 검사로 다운로드가 손상되었거나 바꿔치기된 경우는 잡아낼 수 있지만 릴리스 페이지 자체를 다른 사람이 장악한 경우는 잡아내지 못합니다. GitHub CLI가 있다면 `gh attestation verify Heffy-windows-x64.msi --repo arcticloud/heffy --signer-workflow arcticloud/heffy/.github/workflows/release.yml` 명령으로 이 파일을 GitHub가 이 저장소에서 직접 빌드했는지도 확인할 수 있습니다. 검사 결과가 OK일 때만 설치 파일을 실행하세요.

Heffy는 모든 사용자용으로 `Program Files\Heffy`에 설치되고, 시작 메뉴에 **Heffy**를 추가합니다. 처음 열면 모델을 고르고, 그 키를 붙여 넣고, 무엇을 누구에게 보내는지 읽어 보라고 안내합니다. 사용자가 동의한 뒤에야 화면을 보기 시작합니다.

업그레이드하거나 제거할 때 설치 프로그램은 자신이 실행 중인 Windows 세션에서 설치된 Heffy를 닫으려고 합니다. 그래도 Heffy가 계속 실행 중이면 Windows가 직접 닫으라고 요청할 수 있습니다.

Settings > About의 Check now 또는 트레이 메뉴의 Check for updates를 누르면 Heffy가 GitHub에서 새 버전을 확인하며, 켜 두면 하루에 한 번 확인합니다. Heffy 자체 업데이트 키로 서명된 버전만 내려받고, Heffy를 종료하거나 Restart를 누를 때 설치하므로 스스로 재시작하지 않습니다. 릴리스 페이지에서 새 버전을 이전 버전 위에 설치해도 설정과 키는 그대로 유지됩니다.

## 할 수 있는 일

- **말로 시키기.** Ctrl+Space를 누른 채 할 일을 말하고 키에서 손을 뗍니다. 사용 중인 중국어, 일본어 또는 한국어 입력기가 이미 Ctrl+Space를 쓰고 있다면, Heffy는 처음 실행할 때 Ctrl+Shift+Space를 고릅니다. 두 단축키 모두 Settings(설정)에서 바꿀 수 있습니다. Alt+Shift+Space를 누르면 패널이 열리고, 거기서 말하는 대신 요청을 입력할 수도 있습니다.
- **이름으로 부르기.** "Heffy, 브라우저 열어 줘"라고 말해 보세요. 새로 설치하면 첫 실행의 음성 단계에서 호출어(wake word) 체크박스가 선택되어 있으며, 그 자리에서 선택을 해제하거나 나중에 Settings > Voice에서 끌 수 있습니다. 이 단계를 마치기 전에는 아무것도 듣지 않고, 두뇌가 연결되지 않은 동안에도 아무것도 듣지 않습니다. 듣는 동안에는 트레이 아이콘에 빨간 점이 표시되고 PC에 있는 작은 감지기가 이름을 기다리기 때문에, 이름을 말하기 전에는 아무것도 컴퓨터 밖으로 나가지 않습니다. "Heffy, stop"이라고 하면 언제든 멈춥니다.
- **무엇을 하는지 보기.** 화면의 작은 동반자(종이비행기, 종이 화살표, 또는 아예 없음 중에서 고를 수 있습니다)가 Heffy가 듣고 있는지, 생각 중인지, 작업 중인지 보여 주고, 곧 클릭할 위치를 가리킵니다. 어떤 단계에 사용자의 확인이 필요하면 그 자리에서 묻고, 대답으로는 사용자가 직접 한 마우스 클릭만 받아들입니다.
- **얼마나 맡길지 정하기.** 새로 설치하면 설정에서 한 번 물어봅니다: **Do it for me**(Background, 권장 기본값) 또는 **Only show me**(Dry-run). Background는 사용자가 고른 앱 하나 안에서만 작업하므로, 그동안 PC의 나머지 부분을 계속 쓸 수 있습니다. Dry-run은 어디를 클릭할지 보여 주기만 하고 아무것도 건드리지 않습니다. Drive는 실제 마우스를 움직이고 입력도 하며, 먼저 Settings에서 켜야 합니다. Guide는 설명하고 가리키기만 할 뿐 직접 작업하지는 않습니다.
- **원하는 모델 쓰기.** 설정의 첫 단계에서 두뇌를 연결하며, 다음 단계로 넘어가기 전에 Heffy가 그 두뇌가 응답하는지 확인합니다. 이미 요금을 내고 있는 ChatGPT 요금제를 Codex 앱으로 로그인해서 쓸 수도 있고, OpenRouter, OpenAI, Anthropic, Google Gemini, DeepSeek, Groq 또는 직접 운영하는 OpenAI 호환 서버를 자신의 키로 쓸 수도 있습니다. Ollama나 LM Studio로 PC에서 실행하는 모델도 쓸 수 있는데, 이 경우에는 키가 전혀 필요 없습니다.
- **음성을 보낼 곳 정하기.** Settings > Voice에서 음성 모델(Parakeet, 러시아어용 GigaAM, Canary 또는 Whisper)을 한 번 내려받아 두면, 그때부터는 인터넷 없이 이 컴퓨터에서 바로 음성이 텍스트로 바뀝니다. 자신의 키로 Groq, AssemblyAI, Deepgram, Gemini 또는 OpenAI를 쓰거나, 직접 운영하는 음성 서버를 쓸 수도 있습니다. 두뇌가 DeepSeek이고 다른 음성용 키가 없으면, DeepSeek이 두뇌의 키로 음성을 텍스트로 바꿉니다.
- **답 듣기.** 답은 화면에 표시됩니다. 음성 답변을 켜면 Heffy가 Windows 음성으로 읽어 주기도 하며, 말하기 단축키나 Esc를 누르면 읽기를 멈춥니다.
- **지난 기록 보기.** History(기록)에는 사용자가 요청한 것과 Heffy가 한 일이 표시됩니다. 입력한 글자 수는 기록하지만, 입력한 텍스트 자체는 절대 기록하지 않습니다.

## 안전을 지키는 방법

- **되돌릴 수 없는 일은 먼저 묻습니다.** 메시지나 이메일 보내기, 삭제, 구매나 결제, 비밀번호 입력, 터미널에서 명령 실행은 모두 사용자의 Yes를 기다립니다. 확인 기능을 꺼도 항상 묻는 단계가 있습니다. 앱, 창, 탭을 닫는 단축키(Alt+F4, Ctrl+W, Ctrl+F4, Ctrl+Q), 터미널이나 실행 대화 상자(Run box), 작업 관리자에 무엇이든 입력하는 것, 그리고 프로그램이나 스크립트 파일을 여는 것입니다.
- **언제든 멈출 수 있습니다.** Esc를 두 번 누르면 모든 것이 멈춥니다. Drive와 Dry-run에서는 마우스나 키보드를 건드리기만 해도 멈춥니다.
- **비밀번호는 밖으로 나가지 않습니다.** Heffy는 비밀번호 필드의 내용을 절대 읽지 않습니다. 스크린샷을 보내기 전마다 Windows UI Automation으로 화면을 확인하고 비밀번호 필드를 검게 칠합니다. 그런 필드가 어디 있는지 알 수 없으면 그 스크린샷은 아예 보내지 않습니다. 맨 앞의 창은 매초, 나머지 창은 5 초마다 다시 확인하므로, 두 확인 사이에 나타난 필드는 다음 확인 전까지 보일 수 있고, 앱이 UI Automation에 알리지 않는 필드는 가려지지 않습니다. 말하는 도중에 연결이 끊기면 Heffy가 요청을 다시 말해 달라고 합니다.
- **자기 자신은 건드리지 않습니다.** Heffy는 자신의 창을 클릭하거나 거기에 입력하지 않으며, Settings에서 허용하지 않는 한 자신의 창은 스크린샷에서 빠집니다. 작업이 실행되는 동안에는 Heffy를 덜 신중하게 만드는 설정을 아무도 바꿀 수 없으며, 에이전트 자신도 마찬가지입니다. 먼저 작업을 멈춘 다음에 바꾸세요.
- **키는 Windows 안에 보관됩니다.** 제공업체 키는 Windows Credential Manager(자격 증명 관리자)에 저장되고, Heffy가 실행한 두뇌에만 전달됩니다. 파일이나 로그에는 절대 기록되지 않습니다. 다만 자격 증명 관리자는 다른 Windows 사용자로부터 키를 보호할 뿐, 같은 계정으로 실행하는 다른 프로그램으로부터는 보호하지 못한다는 점을 기억하세요.
- **원격 측정(telemetry)이 없습니다.** Heffy는 저희에게 아무것도 보내지 않습니다. 화면, 음성, 사용 중인 앱의 텍스트는 사용자가 고른 모델 제공업체에만 전송되며, 모델과 음성 모델을 모두 자신의 PC에서 실행하면 아무것도 컴퓨터 밖으로 나가지 않습니다.

무엇이 어디로 가는지 정리하면 다음과 같습니다.

| 무엇을 | 언제 | 누구에게 |
|---|---|---|
| 화면 스크린샷(Background에서는 앱 하나의 스크린샷) | 모델이 다음 단계를 계획할 때마다 | 사용자가 고른 모델 |
| 음성 | 말하기 단축키를 누르고 있는 동안, 또는 이름을 말한 뒤 | 음성-텍스트 변환 제공업체(기본값은 OpenAI). 이 PC의 음성 모델을 쓰면 아무에게도 보내지 않음 |
| 작업 중인 앱의 버튼과 필드 이름 | 모델이 다음 단계를 계획할 때마다 | 사용자가 고른 모델 |

보안 문제를 발견하면 [SECURITY.md](../../SECURITY.md)에 설명된 방법으로 비공개로 알려 주세요.

## Heffy가 데이터를 저장하는 곳

설정은 `%APPDATA%\Heffy`에 있습니다. 기록, 사용자의 앱에 대한 어시스턴트의 메모(30 일간 보관), 로그는 `%LOCALAPPDATA%\Heffy`에 있습니다. 두뇌는 자체 데이터와 내려받은 음성 모델을 `%USERPROFILE%\.heffy`에 보관합니다. 키는 자격 증명 관리자의 `dev.heffy.app` 아래에 있습니다.

제거하면 프로그램, 시작 메뉴 항목, **Open Heffy when I sign in**(로그인할 때 Heffy 열기) 옵션이 삭제됩니다. Heffy를 다시 설치할 때를 대비해 설정, 기록, 키는 남겨 둡니다. 이것까지 지우려면 위의 폴더들을 삭제하고, Control Panel > Credential Manager > Windows Credentials(제어판 > 자격 증명 관리자 > Windows 자격 증명)에서 `dev.heffy.app/`으로 시작하는 항목을 삭제하세요.

## 명령줄에서 쓰기

설치 프로그램은 PATH에 명령 두 개도 추가합니다. `heffy-brain.cmd`는 사용자의 컴퓨터에서 두뇌를 시작하고, `heffy-cli`는 그 두뇌에 요청을 보냅니다. 앱 안의 두뇌는 앱의 연결만 받아들이므로, 명령줄용으로는 따로 하나를 시작하세요.

```powershell
heffy-brain.cmd --port 8799
heffy-cli --brain ws://127.0.0.1:8799/v1/session --text "open Notepad"
```

다른 모드를 요청하지 않으면 `heffy-cli`는 Dry-run으로 실행됩니다. 옵션은 [`clients/windows/README.md`](../../clients/windows/README.md)에 있습니다.

## 직접 빌드하기

빌드하려면 다음이 필요합니다: Windows 10 또는 11 x64, MSVC 도구 체인이 포함된 [Rust](https://rustup.rs), Windows SDK(exe에 아이콘을 넣는 `rc.exe`를 제공합니다), Python 3.13. PC에서의 음성 인식과 호출어에는 Python 3.12 또는 3.13 버전이 필요하므로, 3.13 버전을 고르는 것이 안전합니다. 설치 프로그램을 빌드하려면 PowerShell 7 버전도 필요합니다.

Cargo 출력은 짧은 경로의 폴더에 두세요. 깊은 위치에 체크아웃하면 Windows의 경로 길이 제한(260 자)에 걸리기 때문입니다.

```powershell
git clone https://github.com/arcticloud/heffy
cd heffy
python -m venv .venv
.venv\Scripts\Activate.ps1
pip install -e ".[local-stt]"          # the brain, which the app starts from this environment
$env:CARGO_TARGET_DIR = "C:\ft"
cargo build --locked --manifest-path clients/Cargo.toml -p freefall-app
C:\ft\debug\heffy.exe
```

설치 프로그램을 빌드하려면 `pwsh clients/windows/packaging/build-msi.ps1 -HostPython python`을 실행하세요. 이 명령은 파일을 빌드하기만 하고 다른 일은 하지 않습니다. 서명도, 업로드도, 게시도 하지 않습니다.

테스트는 오프라인으로 실행됩니다. 가짜 모델을 사용하며, 실제 마우스, 키보드, 설정은 절대 건드리지 않습니다.

```powershell
pip install -e ".[dev]"
pytest
cargo test --locked --manifest-path clients/Cargo.toml -p freefall-app -p freefall-windows
```

앱의 구조는 [`clients/windows-app/README.md`](../../clients/windows-app/README.md)에, 설치 프로그램을 빌드하는 방법은 [`clients/windows/README.md`](../../clients/windows/README.md)에 설명되어 있습니다. 풀 리퀘스트를 보내기 전에 [CONTRIBUTING.md](../../CONTRIBUTING.md)를 읽어 주세요.

## 후원과 파트너십

Heffy는 무료 오픈 소스입니다. 유용하게 쓰고 있다면 GitHub Sponsors에서 개발을 후원할 수 있습니다(<https://github.com/sponsors/arcticloud>). Heffy는 후원자와 파트너를 환영합니다. <nikpopovai@proton.me>로 연락해 주세요.

## 라이선스

MIT입니다. [LICENSE](../../LICENSE)를 참고하세요. 설치 파일에 포함된 모든 구성 요소의 라이선스는 [THIRD-PARTY-NOTICES.txt](../../clients/windows/packaging/THIRD-PARTY-NOTICES.txt)에 있으며, 앱의 About > Open-source licences에서도 같은 파일을 열 수 있습니다.
