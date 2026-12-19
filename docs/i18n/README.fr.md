# Heffy

[English](../../README.md) · [Русский](README.ru.md) · [Español](README.es.md) · [Português (Brasil)](README.pt-BR.md) · [Deutsch](README.de.md) · **Français** · [简体中文](README.zh-CN.md) · [日本語](README.ja.md) · [한국어](README.ko.md) · [हिन्दी](README.hi.md) · [العربية](README.ar.md)

> Ceci est une traduction du README anglais tel qu'il était au commit 4f0ff43. En cas de différence, c'est la version anglaise qui fait foi.

Heffy est un assistant vocal et visuel pour Windows. Vous maintenez Ctrl+Space, vous dites ce que vous voulez faire, et Heffy le fait sur votre écran : il trouve le bouton, clique dessus, tape le texte, fait défiler la page. Avant toute action qu'on ne peut pas annuler, comme envoyer un message, supprimer un fichier ou payer, il s'arrête et vous demande d'abord.

Il est gratuit et open source, sous licence MIT. Vous pouvez en savoir plus sur [heffy.dev](https://heffy.dev).

![Heffy — talk to your PC, and it clicks for you](../../docs/assets/heffy-product.png)

## Pour qui

Heffy s'adresse aux personnes qui passent leur journée dans des applications Windows et qui préfèrent dire « ouvre ma dernière facture et envoie-la à Anna » plutôt que de cliquer à travers cinq fenêtres pour y arriver. Il est aussi utile quand vous avez les mains occupées, quand la souris est difficile à utiliser, ou quand vous ne savez tout simplement pas où se trouve un réglage et que vous voulez qu'on vous le montre. En mode Guide, il n'agit jamais : il pointe le bon endroit à l'écran et explique, et c'est vous qui cliquez.

## Installation

Il vous faut Windows 10 ou 11 sur un PC 64 bits. Téléchargez `Heffy-windows-x64.msi` depuis la [page des versions](https://github.com/arcticloud/heffy/releases) et lancez-le. L'installeur contient tout, y compris le Python qui fait tourner le cerveau de Heffy, donc vous n'avez rien d'autre à installer.

L'installeur n'est pas encore signé, donc Windows SmartScreen vous préviendra avant de le lancer. Avant de choisir **More info** (Informations complémentaires) puis **Run anyway** (Exécuter quand même), vérifiez que le fichier est bien celui produit par notre version. Téléchargez `SHA256SUMS` depuis la même version, dans le même dossier, puis exécutez ceci dans PowerShell depuis ce dossier :

```powershell
$f = "Heffy-windows-x64.msi"   # the file you downloaded
$line = @(Select-String -LiteralPath .\SHA256SUMS -SimpleMatch "  $f")
$hash = if (Test-Path -LiteralPath $f) { (Get-FileHash -LiteralPath $f -Algorithm SHA256).Hash }
if ($hash -and $line.Count -eq 1 -and $line[0].Line.Split(" ")[0] -eq $hash) { "OK: matches SHA256SUMS" } else { "STOP: does not match, do not run it" }
```

Les deux fichiers viennent de la même page : cette vérification repère donc un téléchargement abîmé ou remplacé, mais pas une page de versions contrôlée par quelqu'un d'autre. Si vous avez GitHub CLI, la commande `gh attestation verify Heffy-windows-x64.msi --repo arcticloud/heffy --signer-workflow arcticloud/heffy/.github/workflows/release.yml` vérifie en plus que le fichier a bien été produit par le build de GitHub lui-même pour ce dépôt. Ne lancez l'installeur que si la vérification affiche OK.

Heffy s'installe pour tous les utilisateurs dans `Program Files\Heffy` et ajoute **Heffy** au menu Démarrer. À la première ouverture, il vous demande de choisir un modèle, de coller sa clé et de lire ce qu'il va envoyer et à qui. Il ne commence à regarder votre écran qu'une fois que vous avez accepté.

Lors d'une mise à jour ou d'une désinstallation, l'installeur essaie de fermer le Heffy installé dans sa propre session Windows. Si Heffy tourne encore, Windows peut vous demander de le fermer.

Heffy recherche une nouvelle version sur GitHub quand vous cliquez sur Check now dans Settings > About ou sur Check for updates dans le menu de la zone de notification, et une fois par jour si vous laissez cette option activée. Il ne télécharge qu'une version signée avec la clé de mise à jour propre à Heffy, et l'installe quand vous quittez Heffy ou cliquez sur Restart : il ne redémarre donc jamais tout seul. Vous pouvez aussi installer une nouvelle version depuis la page des versions par-dessus l'ancienne, en gardant vos réglages et vos clés.

## Ce qu'il sait faire

- **Parlez-lui.** Maintenez Ctrl+Space, dites ce qu'il faut faire, puis relâchez. Si votre méthode de saisie chinoise, japonaise ou coréenne utilise déjà Ctrl+Space, Heffy prend Ctrl+Shift+Space à son premier démarrage. Vous pouvez changer les deux raccourcis dans Settings (Paramètres). Alt+Shift+Space ouvre le panneau, où vous pouvez taper votre demande au lieu de la dire.
- **Appelez-le par son nom.** Dites « Heffy, ouvre le navigateur ». Sur une nouvelle installation, la case du mot d'activation est cochée à l'étape voix de la première configuration : vous pouvez la décocher à ce moment-là ou la désactiver plus tard dans Settings > Voice. Rien n'écoute tant que vous n'avez pas terminé cette étape, et rien n'écoute tant qu'aucun cerveau n'est connecté. Pendant l'écoute, l'icône dans la zone de notification affiche un point rouge, et un petit détecteur sur votre PC attend le nom, donc rien ne sort de l'ordinateur avant que vous l'ayez prononcé. « Heffy, stop » l'arrête toujours.
- **Voyez ce qu'il fait.** Un petit compagnon à l'écran (un avion en papier, une flèche en papier, ou rien du tout, comme vous préférez) montre si Heffy écoute, réfléchit ou travaille, et pointe l'endroit où il s'apprête à cliquer. Quand une étape a besoin de votre accord, il vous le demande sur place, et seul un clic de votre propre souris compte comme réponse.
- **Choisissez jusqu'où il peut aller.** Sur une nouvelle installation, la configuration demande une fois : **Do it for me** (Background, le mode par défaut recommandé) ou **Only show me** (Dry-run). Background travaille dans une application que vous choisissez pendant que vous continuez à utiliser le reste du PC. Dry-run montre où il cliquerait et ne touche à rien. Drive déplace votre vraie souris et tape au clavier, et vous devez d'abord l'activer dans Settings. Guide explique et pointe, et n'agit jamais.
- **Utilisez le modèle qui vous plaît.** La première étape de la configuration connecte un cerveau, et Heffy vérifie qu'il répond avant que vous continuiez. Ce peut être l'abonnement ChatGPT que vous payez déjà, connecté via l'application Codex ; ou OpenRouter, OpenAI, Anthropic, Google Gemini, DeepSeek, Groq ou votre propre serveur compatible OpenAI, avec votre propre clé ; ou encore un modèle qui tourne sur votre PC via Ollama ou LM Studio, qui ne demande aucune clé.
- **Choisissez où va votre voix.** Dans Settings > Voice, vous pouvez télécharger une fois pour toutes un modèle de reconnaissance vocale (Parakeet, GigaAM pour le russe, Canary ou Whisper), et à partir de là votre voix est transformée en texte directement sur cet ordinateur, sans internet. Vous pouvez aussi utiliser Groq, AssemblyAI, Deepgram, Gemini ou OpenAI avec votre clé, ou votre propre serveur de reconnaissance vocale. Avec un cerveau DeepSeek et aucune autre clé vocale, c'est DeepSeek qui transforme votre voix en texte avec la clé du cerveau.
- **Écoutez la réponse.** Les réponses s'affichent à l'écran. Si vous activez les réponses parlées, Heffy les lit aussi à voix haute avec une voix Windows, et il s'arrête quand vous appuyez sur le raccourci pour parler ou sur Esc.
- **Revenez en arrière.** History montre ce que vous avez demandé et ce que Heffy a fait. Il enregistre combien de caractères il a tapés, jamais le texte lui-même.

## Comment il vous protège

- **Il demande avant ce qui ne peut pas être annulé.** Envoyer un message ou un e-mail, supprimer, acheter ou payer, saisir un mot de passe et lancer une commande dans un terminal : tout cela attend votre Oui. Certaines étapes demandent toujours, même si vous désactivez les confirmations : les raccourcis qui ferment une application, une fenêtre ou un onglet (Alt+F4, Ctrl+W, Ctrl+F4, Ctrl+Q), tout ce qui est tapé dans un terminal, dans la boîte Exécuter ou dans le Gestionnaire des tâches, et l'ouverture d'un programme ou d'un fichier de script.
- **Vous pouvez toujours l'arrêter.** Appuyez deux fois sur Esc et tout s'arrête. En Drive et en Dry-run, toucher la souris ou le clavier l'arrête aussi.
- **Les mots de passe restent à l'écart.** Heffy ne lit jamais le contenu d'un champ de mot de passe. Avant d'envoyer chaque capture d'écran, il examine l'écran avec Windows UI Automation et peint les champs de mot de passe en noir. S'il ne peut pas savoir où se trouve un tel champ, il n'envoie pas du tout cette capture. Il revérifie la fenêtre au premier plan chaque seconde et les autres fenêtres toutes les 5 secondes : un champ qui apparaît entre deux vérifications peut donc rester visible jusqu'à la suivante, et les champs qu'une application ne signale pas à UI Automation ne sont pas couverts. Si la connexion coupe pendant que vous parlez, Heffy vous demande de répéter votre demande.
- **Il ne se touche pas lui-même.** Heffy ne clique et ne tape jamais dans ses propres fenêtres, et ses fenêtres sont exclues des captures d'écran sauf si vous l'autorisez dans Settings. Pendant qu'une tâche tourne, personne ne peut modifier les réglages qui rendent Heffy moins prudent, pas même l'agent lui-même. Arrêtez d'abord la tâche, puis modifiez-les.
- **Vos clés restent dans Windows.** Les clés des fournisseurs sont stockées dans le Credential Manager de Windows (Gestionnaire d'identification) et ne vont qu'au cerveau que Heffy démarre. Elles ne sont jamais écrites dans des fichiers ni dans des journaux. Gardez en tête que le Credential Manager les protège des autres utilisateurs de Windows, mais pas des autres programmes que vous lancez avec votre propre compte.
- **Aucune télémétrie.** Heffy ne nous envoie rien. Votre écran, votre voix et le texte de l'application que vous utilisez ne vont qu'aux fournisseurs de modèles que vous avez choisis, et avec un modèle et une reconnaissance vocale qui tournent sur votre propre PC, rien ne sort de l'ordinateur.

Voici ce qui part, et vers qui :

| Quoi | Quand | À qui |
|---|---|---|
| Une capture de votre écran (ou d'une seule application en mode Background) | À chaque fois que le modèle prépare l'étape suivante | Le modèle que vous avez choisi |
| Votre voix | Pendant que vous maintenez le raccourci pour parler, ou après avoir prononcé le nom | Votre fournisseur de transcription vocale (OpenAI par défaut), ou personne si vous utilisez un modèle vocal sur ce PC |
| Les noms des boutons et des champs de l'application dans laquelle il travaille | À chaque fois que le modèle prépare l'étape suivante | Le modèle que vous avez choisi |

Si vous trouvez un problème de sécurité, signalez-le en privé comme l'explique [SECURITY.md](../../SECURITY.md).

## Où Heffy range ses données

Les réglages sont dans `%APPDATA%\Heffy`. L'historique, les notes de l'assistant sur vos applications (conservées 30 jours) et les journaux sont dans `%LOCALAPPDATA%\Heffy`. Le cerveau garde ses données et les modèles vocaux téléchargés dans `%USERPROFILE%\.heffy`. Les clés sont dans le Credential Manager, sous `dev.heffy.app`.

La désinstallation supprime le programme, l'entrée du menu Démarrer et l'option **Open Heffy when I sign in**. Vos réglages, votre historique et vos clés restent, au cas où vous réinstalleriez Heffy. Pour les supprimer aussi, effacez les dossiers ci-dessus et les entrées qui commencent par `dev.heffy.app/` dans Control Panel > Credential Manager > Windows Credentials (Panneau de configuration > Gestionnaire d'identification > Informations d'identification Windows).

## En ligne de commande

L'installeur ajoute aussi deux commandes au PATH. `heffy-brain.cmd` démarre un cerveau sur votre propre ordinateur, et `heffy-cli` lui envoie une demande. Le cerveau intégré à l'application n'accepte que l'application, donc lancez-en un séparé pour la ligne de commande :

```powershell
heffy-brain.cmd --port 8799
heffy-cli --brain ws://127.0.0.1:8799/v1/session --text "open Notepad"
```

`heffy-cli` tourne en Dry-run, sauf si vous demandez un autre mode. Les options sont décrites dans [`clients/windows/README.md`](../../clients/windows/README.md).

## Le compiler vous-même

Il vous faut Windows 10 ou 11 x64, [Rust](https://rustup.rs) avec la toolchain MSVC, le Windows SDK (il fournit `rc.exe`, qui intègre l'icône dans l'exe) et Python 3.13. La reconnaissance vocale sur votre PC et le mot d'activation nécessitent Python 3.12 ou 3.13, donc 3.13 est le choix le plus sûr. Pour construire l'installeur, il vous faut aussi PowerShell 7.

Mettez la sortie de Cargo dans un dossier au chemin court, car un checkout trop profond se heurte à la limite de 260 caractères des chemins Windows :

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

Pour construire l'installeur, lancez `pwsh clients/windows/packaging/build-msi.ps1 -HostPython python`. Il produit le fichier et rien d'autre : il ne signe rien, n'envoie rien et ne publie rien.

Les tests tournent hors ligne. Ils utilisent un faux modèle et ne touchent jamais à votre vraie souris, à votre clavier ni à vos réglages :

```powershell
pip install -e ".[dev]"
pytest
cargo test --locked --manifest-path clients/Cargo.toml -p freefall-app -p freefall-windows
```

L'architecture de l'application est décrite dans [`clients/windows-app/README.md`](../../clients/windows-app/README.md), et la construction de l'installeur dans [`clients/windows/README.md`](../../clients/windows/README.md). Lisez [CONTRIBUTING.md](../../CONTRIBUTING.md) avant d'envoyer une pull request.

## Sponsors et partenaires

Heffy est gratuit et open source. S'il vous est utile, vous pouvez sponsoriser son développement sur GitHub Sponsors : https://github.com/sponsors/arcticloud. Heffy est ouvert aux sponsors et aux partenaires : écrivez à nikpopovai@proton.me.

## Licence

MIT, voir [LICENSE](../../LICENSE). Les licences de tout ce que contient l'installeur se trouvent dans [THIRD-PARTY-NOTICES.txt](../../clients/windows/packaging/THIRD-PARTY-NOTICES.txt), et l'application ouvre ce même fichier depuis About > Open-source licences.
