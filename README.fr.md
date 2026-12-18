# dofus-data-kit

`dofusdk` télécharge les enregistrements JSON complets de l’API communautaire DofusDB. Chaque collection a son fichier et le manifeste indique la version du jeu, les filtres appliqués et les sommes SHA-256. Les données restent disponibles dans leur forme d’origine pour que chaque application puisse les adapter à ses besoins.

## Installer et démarrer

Exécutez ces commandes depuis ce dossier avec Rust stable 1.89 ou plus récent.

```bash
cargo install --path . --locked
dofusdk --version
dofusdk list
```

Une fois la distribution publiée, les archives fourniront un exécutable autonome pour macOS Apple Silicon et Intel, Windows x86-64 et Linux x86-64 et ARM64. Les distributions npm, Python et Cargo sont préparées. Les [instructions de distribution](docs/distribution.md) détaillent leur activation et les prérequis.

## Télécharger et vérifier

L’accès à l’API de production est soumis aux conditions de DofusDB.

```bash
dofusdk version
dofusdk fetch items effects --out './mes données'
dofusdk validate './mes données'
dofusdk check --out './mes données' --json
dofusdk update --out './mes données'
```

```powershell
dofusdk fetch items --filter 'level[$gte]=190' --out '.\mes données'
dofusdk diff '.\anciennes données' '.\mes données' --detailed
```

`fetch --all` télécharge toutes les collections du registre. `update --force` actualise les données même si la version du jeu est identique. Un fichier `dofusdb.toml` facultatif permet de mémoriser les paramètres de l’API, la sélection et la destination. Consultez le [README anglais](README.md), les [exemples TOML](examples/dofusdb.toml) et les [codes de sortie](docs/cli.md).

Pour exploiter les sorts de classe, exportez les classes, les fiches de sorts,
leurs niveaux et leurs variantes. Les collections de sorts couvrent le
catalogue de DofusDB. Les identifiants des classes et des variantes permettent
de retrouver les sorts associés à chaque classe.

```bash
dofusdk fetch breeds spells spell-levels spell-variants --out ./sorts
```

Utilisez `--require-version` pour exiger une version du jeu identique aux
deux lectures qui encadrent le téléchargement. `--replace` est nécessaire
pour retirer une collection ou appliquer un nouvel ensemble de filtres non
vide à une collection déjà exportée.

Ce projet communautaire est indépendant d’Ankama et de DofusDB. La licence MIT couvre le code source du fetcher. Les contenus du jeu restent soumis aux droits applicables, et l’usage des données dépend des conditions de DofusDB et des accords obtenus.

Données issues de DofusDB. Utilisation soumise à la LPNC-IA 1.0. [Conditions de DofusDB](https://api.dofusdb.fr/)
