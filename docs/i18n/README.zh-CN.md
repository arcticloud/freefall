# Heffy

[English](../../README.md) · [Русский](README.ru.md) · [Español](README.es.md) · [Português (Brasil)](README.pt-BR.md) · [Deutsch](README.de.md) · [Français](README.fr.md) · **简体中文** · [日本語](README.ja.md) · [한국어](README.ko.md) · [हिन्दी](README.hi.md) · [العربية](README.ar.md)

> 本文译自提交 4f0ff43 时的英文 README，两者不一致时以英文版为准。

Heffy 是一款 Windows 上的语音和屏幕助手。按住 Ctrl+Space，说出你想做的事，Heffy 就会在你的屏幕上替你完成：找到按钮、点击它、输入文字、滚动页面。在执行任何无法撤回的操作之前，比如发送消息、删除文件或付款，它会先停下来问你。

它免费开源，采用 MIT 许可证。更多介绍请见 [heffy.dev](https://heffy.dev)。

![Heffy — talk to your PC, and it clicks for you](../../docs/assets/heffy-product.png)

## 适合谁用

Heffy 适合整天在 Windows 应用里工作的人：与其点开五个窗口，不如直接说一句“打开我最近的那张发票，发给 Anna”。当你腾不出手、用鼠标不方便，或者只是不知道某个设置藏在哪里、想让人指给你看时，它也能帮上忙。在 Guide（引导）模式下，它完全不动手：只在屏幕上指出正确的位置并加以说明，由你自己去点击。

## 安装

你需要一台装有 Windows 10 或 11 的 64 位电脑。从 [releases 页面](https://github.com/arcticloud/heffy/releases)下载 `Heffy-windows-x64.msi` 并运行。安装包里已经包含了所需的一切，包括运行 Heffy 大脑的 Python，所以不需要再另外安装任何东西。

安装包目前还没有签名，因此在运行前 Windows SmartScreen 会发出警告。在你选择 **More info**（更多信息），再点 **Run anyway**（仍要运行）之前，请先确认这个文件确实是我们的发布流程构建出来的。从同一个发布页面把 `SHA256SUMS` 下载到同一个文件夹，然后在该文件夹中用 PowerShell 运行：

```powershell
$f = "Heffy-windows-x64.msi"   # the file you downloaded
$line = @(Select-String -LiteralPath .\SHA256SUMS -SimpleMatch "  $f")
$hash = if (Test-Path -LiteralPath $f) { (Get-FileHash -LiteralPath $f -Algorithm SHA256).Hash }
if ($hash -and $line.Count -eq 1 -and $line[0].Line.Split(" ")[0] -eq $hash) { "OK: matches SHA256SUMS" } else { "STOP: does not match, do not run it" }
```

两个文件来自同一个页面，所以这一步能发现下载损坏或被替换的情况，但如果发布页面本身被别人控制，它就查不出来了。如果你装了 GitHub CLI，还可以运行 `gh attestation verify Heffy-windows-x64.msi --repo arcticloud/heffy --signer-workflow arcticloud/heffy/.github/workflows/release.yml`，它会核实这个文件确实是 GitHub 自己为本仓库构建出来的。只有检查结果显示 OK 时，才运行安装包。

Heffy 会为所有用户安装到 `Program Files\Heffy`，并在开始菜单中添加 **Heffy**。第一次打开时，它会请你选择一个模型、粘贴对应的密钥，并阅读它会发送哪些内容、发给谁。只有在你同意之后，它才会开始查看你的屏幕。

升级或卸载时，安装程序会尝试在它所在的 Windows 会话中关闭已安装的 Heffy。如果 Heffy 仍在运行，Windows 可能会请你手动关闭它。

在 Settings > About 中按 Check now，或在托盘菜单中按 Check for updates 时，Heffy 会到 GitHub 检查新版本；如果保持开启，每天还会检查一次。它只下载用 Heffy 自己的更新密钥签名的版本，并在你退出 Heffy 或按 Restart 时安装，所以它从不自行重启。你也可以从 releases 页面直接覆盖安装新版本，设置和密钥都会保留。

## 它能做什么

- **跟它说话。** 按住 Ctrl+Space，说出要做的事，然后松开。如果你的中文、日文或韩文输入法已经占用了 Ctrl+Space，Heffy 第一次启动时会改用 Ctrl+Shift+Space。这两个快捷键都可以在 Settings（设置）中修改。按 Alt+Shift+Space 会打开面板，你也可以在那里用打字的方式提出请求。
- **叫它的名字。** 说“Heffy，打开浏览器”。全新安装时，首次运行的语音步骤里唤醒词选项默认已勾选，你可以当场取消勾选，也可以之后在 Settings > Voice 中关闭。在你完成这一步之前，什么都不会监听；没有连接大脑时，也什么都不会监听。监听期间，托盘图标上会显示一个红点，由你电脑上的一个小检测器等待名字出现，所以在你说出名字之前，任何内容都不会离开这台电脑。说“Heffy, stop”总能让它停下来。
- **看到它在做什么。** 屏幕上有一个小伙伴（纸飞机或纸箭头，也可以不要，随你选），它会显示 Heffy 是在听、在思考还是在操作，并指向它即将点击的位置。当某一步需要你同意时，它会就地询问，而且只有你自己的鼠标点击才算回答。
- **决定它能做多少。** 全新安装时，设置会问你一次：**Do it for me**（Background，推荐的默认模式）或 **Only show me**（Dry-run）。Background 模式只在你选定的一个应用里操作，同时你可以继续使用电脑上的其他部分。Dry-run 只显示它会点哪里，什么都不碰。Drive 模式会移动你真实的鼠标并打字，必须先在 Settings 中开启。Guide 只讲解和指示，从不动手。
- **用你喜欢的模型。** 设置的第一步是连接大脑，Heffy 会先确认它能正常应答，再让你继续。它可以是你已经在付费的 ChatGPT 套餐（通过 Codex 应用登录），也可以是用你自己的密钥接入的 OpenRouter、OpenAI、Anthropic、Google Gemini、DeepSeek、Groq 或你自己的 OpenAI 兼容服务器，还可以是通过 Ollama 或 LM Studio 在你电脑上运行的模型，这种完全不需要密钥。
- **决定你的声音发往哪里。** 在 Settings > Voice 中，你可以一次性下载一个语音模型（Parakeet、适用于俄语的 GigaAM、Canary 或 Whisper），之后你的语音就直接在这台电脑上转成文字，不需要联网。你也可以用自己的密钥使用 Groq、AssemblyAI、Deepgram、Gemini 或 OpenAI，或者使用你自己的语音服务器。如果大脑用的是 DeepSeek，又没有其他语音密钥，就由 DeepSeek 用大脑的密钥把你的语音转成文字。
- **听到回答。** 回答会显示在屏幕上。如果你开启了语音回复，Heffy 还会用 Windows 的语音把回答读出来，按下说话快捷键或 Esc 就能让它停下。
- **回顾记录。** History（历史记录）会显示你提了什么要求、Heffy 做了什么。它只记录输入了多少个字符，从不记录文字本身。

## 它如何保护你

- **无法撤销的操作，先问你。** 发送消息或邮件、删除、购买或付款、输入密码，以及在终端中运行命令，都要等你点 Yes。有些步骤即使你关闭了确认也一定会询问：用快捷键关闭应用、窗口或标签页（Alt+F4、Ctrl+W、Ctrl+F4、Ctrl+Q）；在终端、“运行”对话框（Run box）或任务管理器中输入任何内容；打开程序或脚本文件。
- **你随时都能让它停下。** 连按两次 Esc，一切都会停止。在 Drive 和 Dry-run 模式下，碰一下鼠标或键盘也会让它停下。
- **密码不会外泄。** Heffy 从不读取密码框里的内容。每张截图发出之前，它都会用 Windows UI Automation 检查屏幕，并把密码框涂黑。如果无法确定这类输入框的位置，它就干脆不发送那张截图。它每秒重新检查一次最前面的窗口，每 5 秒检查一次其他窗口，所以在两次检查之间新出现的输入框，在下一次检查之前可能会显露出来；而应用没有报告给 UI Automation 的输入框则不在保护范围内。如果你说话时连接断开，Heffy 会请你把请求再说一遍。
- **它不碰自己。** Heffy 从不在自己的窗口里点击或输入，而且除非你在 Settings 中允许，它自己的窗口不会出现在截图里。任务运行期间，任何人都无法修改那些会让 Heffy 变得不那么谨慎的设置，智能体本身也不行。要改的话，请先停止任务。
- **密钥留在 Windows 里。** 各服务商的密钥保存在 Windows Credential Manager（凭据管理器）中，只会交给 Heffy 启动的大脑。它们从不会被写进文件或日志。请注意，凭据管理器能防住其他 Windows 用户，但防不住你用自己账户运行的其他程序。
- **没有遥测。** Heffy 不会向我们发送任何东西。你的屏幕、你的声音以及你正在使用的应用中的文字，只会发给你选择的模型服务商；如果模型和语音模型都在你自己的电脑上，那么任何内容都不会离开这台电脑。

以下是各项内容的去向：

| 内容 | 何时 | 发给谁 |
|---|---|---|
| 你的屏幕截图（Background 模式下为单个应用的截图） | 每次模型规划下一步时 | 你选择的模型 |
| 你的语音 | 按住说话快捷键期间，或说出名字之后 | 你的语音转文字服务商（默认为 OpenAI）；如果使用本机上的语音模型，则不发给任何人 |
| 它正在操作的应用中按钮和输入框的名称 | 每次模型规划下一步时 | 你选择的模型 |

如果你发现安全问题，请按照 [SECURITY.md](../../SECURITY.md) 中的说明私下报告。

## Heffy 把数据存在哪里

设置位于 `%APPDATA%\Heffy`。历史记录、助手关于你所用应用的笔记（保留 30 天）以及日志位于 `%LOCALAPPDATA%\Heffy`。大脑把它的数据和下载的语音模型存放在 `%USERPROFILE%\.heffy`。密钥保存在凭据管理器中的 `dev.heffy.app` 下。

卸载会移除程序、开始菜单项以及 **Open Heffy when I sign in**（登录时打开 Heffy）选项。你的设置、历史记录和密钥会保留下来，以备你重新安装 Heffy。如果也想删除它们，请删除上面提到的文件夹，并在 Control Panel > Credential Manager > Windows Credentials（控制面板 > 凭据管理器 > Windows 凭据）中删除以 `dev.heffy.app/` 开头的条目。

## 命令行用法

安装程序还会把两个命令加入 PATH。`heffy-brain.cmd` 在你自己的电脑上启动一个大脑，`heffy-cli` 向它发送请求。应用内置的大脑只接受应用本身的连接，所以请为命令行单独启动一个：

```powershell
heffy-brain.cmd --port 8799
heffy-cli --brain ws://127.0.0.1:8799/v1/session --text "open Notepad"
```

除非你指定其他模式，否则 `heffy-cli` 以 Dry-run 模式运行。选项说明见 [`clients/windows/README.md`](../../clients/windows/README.md)。

## 自己构建

你需要 Windows 10 或 11 x64、带 MSVC 工具链的 [Rust](https://rustup.rs)、Windows SDK（它提供 `rc.exe`，用来把图标放进 exe）以及 Python 3.13。本机语音识别和唤醒词需要 Python 3.12 或 3.13，所以选 3.13 最稳妥。要构建安装包，还需要 PowerShell 7。

请把 Cargo 的输出放到一个路径较短的文件夹里，因为检出目录太深会触发 Windows 260 个字符的路径长度限制：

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

要构建安装包，请运行 `pwsh clients/windows/packaging/build-msi.ps1 -HostPython python`。它只构建文件，别的什么都不做：不签名、不上传，也不发布任何东西。

测试可以离线运行。它们使用假模型，从不触碰你真实的鼠标、键盘或设置：

```powershell
pip install -e ".[dev]"
pytest
cargo test --locked --manifest-path clients/Cargo.toml -p freefall-app -p freefall-windows
```

应用的整体结构见 [`clients/windows-app/README.md`](../../clients/windows-app/README.md)，安装包的构建方式见 [`clients/windows/README.md`](../../clients/windows/README.md)。提交 pull request 之前，请先阅读 [CONTRIBUTING.md](../../CONTRIBUTING.md)。

## 赞助与合作

Heffy 免费且开源。如果它对你有用，可以通过 GitHub Sponsors 赞助它的开发：<https://github.com/sponsors/arcticloud>。Heffy 欢迎赞助方和合作伙伴，请写信至 <nikpopovai@proton.me>。

## 许可证

MIT，见 [LICENSE](../../LICENSE)。安装包中附带的所有组件的许可证都在 [THIRD-PARTY-NOTICES.txt](../../clients/windows/packaging/THIRD-PARTY-NOTICES.txt) 中，应用里的 About > Open-source licences 打开的也是同一个文件。
