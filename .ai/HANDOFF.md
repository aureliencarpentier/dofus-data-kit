# Reprise du projet dofusdb-fetcher

État au 15 décembre 2026 après la migration et la revue de Brisouf.

**Brisouf utilise désormais dofusdb-fetcher. Enklume reste à migrer.** Le binaire local annonce la version 0.1.1, toujours marquée « Unreleased ». Deux corrections de robustesse restent ouvertes dans l’adaptateur de Brisouf. Elles sont indépendantes de la migration d’Enklume.

Le dossier local s’appelle `dofus-fetcher`, le package Cargo `dofusdb-fetcher`, la bibliothèque `dofusdb_fetcher` et le binaire `dofusdb`. À la rédaction, ce dossier ne contient pas de `.git`. Vérifier l’état du répertoire au moment de la reprise avant de supposer qu’une branche, un tag ou un dépôt distant existe.

## Décisions prises avec le propriétaire

- Mutualiser la récupération des données de Dofus 3 dans un projet Rust indépendant, utilisable depuis un terminal ou une bibliothèque.
- Utiliser exclusivement l’API HTTP de DofusDB. La piste de l’extraction locale des fichiers Unity a été examinée puis écartée.
- Fournir un tableau JSON par collection et un manifeste commun. Préserver tous les champs des enregistrements, y compris les objets imbriqués, traductions, valeurs sentinelles, champs inconnus et nombres de grande précision.
- Laisser chaque application construire son adaptateur. Les règles du solveur, le choix des équipements, le calcul du brisage et les associations entre effets et runes appartiennent aux consommateurs.
- Reporter la distribution communautaire. Les scripts npm, Python et les workflows de release existent. Aucune publication n’est nécessaire pour commencer l’intégration locale. Utiliser le binaire compilé depuis les sources et vérifier sa version.

## Repères dans le code

| Point d’entrée | Responsabilité |
|---|---|
| [src/lib.rs](../src/lib.rs), [src/client.rs](../src/client.rs) | API Rust, erreurs typées, HTTP, pagination, limitation partagée du débit et nouvelles tentatives |
| [src/collections.rs](../src/collections.rs), [src/json.rs](../src/json.rs) | Registre, filtres, identifiants, préservation du JSON brut et comparaison numérique |
| [src/export/mod.rs](../src/export/mod.rs) | Acquisition, vérification de version, mise à jour et protection des sélections |
| [src/export/transaction.rs](../src/export/transaction.rs) | Verrous, préparation, sauvegarde, publication du manifeste en dernier et reprise après interruption |
| [src/export/manifest.rs](../src/export/manifest.rs), [src/export/diff.rs](../src/export/diff.rs) | Validation hors ligne, SHA-256, compteurs, unicité et comparaison |
| [src/main.rs](../src/main.rs), [src/cli/config.rs](../src/cli/config.rs) | Commandes, sorties humaines et JSON, configuration TOML et priorités |

Lire les [principes d’architecture](../docs/architecture.md), le [contrat d’export](../docs/export-format.md), le [schéma du manifeste](../schemas/manifest.schema.json) et les [observations sur DofusDB](../docs/dofusdb-api.md) avant de modifier ces contrats.

## Reproduire les vérifications

Depuis la racine du projet, avec Rust stable et les dépendances disponibles localement ou via Cargo, exécuter les commandes suivantes.

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-features
cargo build --locked --workspace --release
cargo package --list --allow-dirty
./target/release/dofusdb --version
./target/release/dofusdb list --json
```

La suite standard utilise des serveurs HTTP locaux. Si tous les tests d’intégration échouent sur `bind mock HTTP server`, vérifier les permissions localhost de l’environnement. Le test de production est volontairement séparé et contacte DofusDB. Pour le lancer lorsque pertinent, utiliser `cargo test --locked --test live -- --ignored --nocapture`. Il vérifie des échantillons et ne remplace pas un export complet.

### Préserver les données existantes

**Attention à `data/`.** Au moment de la revue, ce dossier contient un export v0.1.0 de 105 runes filtrées par `typeId=78`. Le [TOML d’exemple](../examples/dofusdb.toml) cible justement `./data`. Passer de cette sélection filtrée à une collection complète est autorisé sans `--replace`. Toujours préciser un nouveau `--out` pour une expérience indépendante.

Pour une acquisition réelle, si elle est demandée, utiliser par exemple ce scénario sous macOS ou Linux. Conserver le chemin affiché pour réutiliser le même export pendant les comparaisons.

```sh
bin=./target/release/dofusdb
out="$(mktemp -d)" || exit 1
printf 'Export dans %s\n' "$out"
"$bin" fetch --all --require-version --concurrency 2 --delay 250 --out "$out" &&
  "$bin" validate "$out" &&
  "$bin" diff "$out" "$out" --json
```

- Pour les pipelines consommateurs, privilégier `--require-version` ou `dataset.require_version = true`. Deux lectures identiques encadrent l’acquisition. L’API peut toujours changer au cours d’une même version.
- `check` compare uniquement les versions. Codes 0 pour identiques, 10 pour différentes, 11 pour un manifeste absent et 12 pour une comparaison impossible. `validate` vérifie les fichiers hors ligne. `diff` peut retourner 0 avec des différences, examiner son JSON.
- `update` réutilise le manifeste en l’absence de sélection explicite. `--force` impose le téléchargement. `--replace` autorise le retrait de collections ou un changement vers des filtres non vides différents. Une nouvelle sélection explicite peut effacer les anciens filtres. Voir [configuration](../docs/configuration.md) et [CLI](../docs/cli.md).
- Un export constitue un ensemble cohérent. Conserver le manifeste avec ses fichiers. Un lecteur externe peut observer des fichiers en cours de remplacement. Lancer l’adaptateur après le succès de la commande et éviter toute écriture concurrente pendant l’import.

## Ce qui a été vérifié en v0.1.1

La stabilisation a corrigé les deux échecs de la v0.1.0 liés aux timeouts et à la configuration. Elle a remplacé le parseur TOML maison, ajouté les diagnostics typés et les protections de remplacement et de version, renforcé les tests transactionnels et exclu les exports et archives du package Cargo.

Lors de la revue sur macOS ARM64, les 33 tests standard ont réussi (16 bibliothèque, 2 CLI, 15 intégration), ainsi que le formatage, Clippy et la compilation release. L’ancien export filtré et l’export complet ont été validés avec le binaire recompilé. La comparaison de l’export complet avec lui-même était vide. Les 105 runes étaient identiques après lecture JSON dans les deux exports.

Le [rapport de production du 14 décembre](../reports/api-validation/2026-12-14.md) documente l’acquisition effectuée pendant l’implémentation. La revue a réutilisé cet export temporaire sans relancer le téléchargement. Sa présence sur disque n’est pas garantie. Windows et Linux restent à vérifier.

| Repère | Valeur observée |
|---|---|
| Logiciel / schéma du manifeste / jeu | 0.1.1 / 1 / 3.8.4.8 |
| Volume | 28 910 enregistrements, environ 314 Mo |
| Acquisition | 584 requêtes, 297 s, pic mémoire de 31,47 Mio |
| Collections | items, item-sets, item-types, item-super-types, characteristics, effects, breeds, recipes |
| Identifiants | `id` pour sept collections, `resultId` pour les recettes |

Ces chiffres décrivent un export daté. Ne pas en faire des assertions permanentes sur les prochaines versions.

## État des intégrations

Les chemins de travail ci-dessous partent de la racine de `dofus-fetcher`. Lire les instructions propres à chaque projet consommateur avant d’y intervenir.

### Brisouf — migration intégrée dans `../dofus-brisage-tools`

Le commit `1978d26` de Brisouf contient la migration, les tests et la procédure d’actualisation. Le [script d’import](../../dofus-brisage-tools/scripts/import_items.py) remplace `--stuffer` et le téléchargement séparé des runes par `--export`. L’application distribuée reste autonome. Rust et l’accès à DofusDB servent uniquement à l’acquisition des données.

- Deux collections **complètes et sans filtre**, `items` et `effects`, suffisent. Un export des huit collections convient aussi. Le script contrôle le manifeste de schéma 1, la version du jeu, les tailles, les empreintes, les compteurs et l’unicité des identifiants des deux collections.
- Brisouf sélectionne les équipements via `type.superType.name.fr`, lit `type.name.fr` et `effects`, puis extrait les runes de type 78. Les poids, les libellés, les runes de base et le nommage des variantes restent propres à Brisouf.
- Conserver l’export brut hors de Git. Brisouf versionne `items.json` avec `game_version`, `rune_effects.json` et `runes.json` sous `src/brisage/data/`.

Pour reproduire la mise à jour depuis la racine du fetcher, le chemin temporaire ci-dessous était encore présent le 15 décembre. S’il a disparu, utiliser un autre export validé. Pour une nouvelle acquisition limitée à Brisouf, voir le [README de Brisouf](../../dofus-brisage-tools/README.md#actualiser-les-données-du-jeu). La commande d’import réécrit les trois fichiers embarqués.

```sh
out=/private/tmp/dofusdb-v011.c9D8HSqQ/export
./target/release/dofusdb validate "$out" &&
  (cd ../dofus-brisage-tools && uv run python scripts/import_items.py --export "$out")
```

**Résultats de la revue.** L’import dans un répertoire temporaire a reproduit les trois fichiers octet pour octet. Entre les versions du jeu 3.7.1.1 et 3.8.4.8, le catalogue passe de 3 617 à 3 660 équipements. La comparaison par nom donne 45 ajouts, 19 modifications et deux disparitions (`Amu pas buzay` et `Amubuzay`). Le journal SQLite utilise les noms pour retrouver les coûts et coefficients historiques. Les 51 associations effets/runes et les 105 noms de runes restent identiques. Le calcul à 100 % a réussi sur les 3 660 équipements.

Les 25 tests de `tests/test_import_items.py` et `tests/test_theory.py` passent sur `1978d26`. Lors de la revue, la suite complète se bloquait sur une fenêtre modale. Avec fermeture automatique des fenêtres modales, les mêmes 47 tests échouaient avant et après migration, notamment en OCR, vision et interface. Une exécution complète en environnement graphique reste à vérifier.

#### Suivi de revue dans Brisouf

Les deux cas P2 ont été reproduits et restent ouverts dans `1978d26`. Ajouter un test de régression pour chacun dans [tests/test_import_items.py](../../dofus-brisage-tools/tests/test_import_items.py).

1. **Restauration après interruption.** Dans `write_outputs`, une interruption entre `Path.replace` et `published.append` laisse le dernier fichier remplacé hors de la restauration et les sauvegardes peuvent être supprimées. Couvrir les interruptions juste avant et juste après le remplacement.
2. **Poids de rune nul.** Dans `build_rune_effects`, refuser une puissance non finie ou non strictement positive après arrondi à quatre décimales, avant publication. Un export validé par la CLI avec une puissance nulle provoque une division par zéro dans `Item.runes`.

Deux améliorations P3 complètent la revue. Signaler les exclusions pour données manquantes et tester sur les fichiers embarqués l’unicité des noms, les références effets/runes, les poids et le calcul de chaque équipement.

### Enklume — prochaine migration dans `../dofus-stuffer`

Lire `scripts/fetch_dofusdb.py`, `dofus_stuffer/data_model/loader.py` et les deux scripts `dump_*.py`. Les fichiers actuels de `data/raw/` sont déjà réduits et transformés. Utiliser un répertoire distinct pour l’export complet.

- Reproduire dans l’adaptateur la sélection d’équipements, les champs `superTypeId`, `typeName`, `slotPositions`, la conversion de `itemSetId = -1` en valeur nulle et la réduction des membres des panoplies en `itemIds`. Attention aux noms de fichiers avec tirets ou underscores.
- Préserver `game_version` et `fetched_at` pour l’affichage dans Enklume. Conserver le fonctionnement statique du build et du navigateur.
- À la revue, Enklume utilisait le jeu 3.8.2.5 et le nouvel export 3.8.4.8. Tester d’abord l’ancien et le nouvel adaptateur sur les mêmes enregistrements. Évaluer ensuite les différences liées à la mise à jour du jeu. Régénérer les deux dumps, lancer les tests client et le build selon les instructions du projet.

Pour Enklume, privilégier des exports complets locaux ignorés par Git et des données adaptées versionnées avec leur provenance. Ce choix de stockage reste à confirmer lors de l’intégration. Conserver l’export source si une reproduction exacte ultérieure est nécessaire.

### Particularités des données

Sur l’export 3.8.4.8, l’objet 34569 référence le type absent 264. Certains `possibleEffects` réfèrent à des effets absents et six définitions d’effets à des caractéristiques absentes. Le rapport détaille ces cas. Conserver les données sources et décider dans chaque adaptateur comment signaler ou traiter les références manquantes.

## Sujets ouverts dans le fetcher

Aucun de ces points n’a bloqué la migration de Brisouf.

1. **Disque plein.** La restauration dans `src/export/transaction.rs` recopie les sauvegardes. Une erreur ENOSPC peut aussi bloquer la restauration. Risque identifié par lecture du code. Prévoir un test déterministe avant de changer la stratégie de reprise.
2. **Validation du manifeste.** La CLI accepte certaines variantes refusées par le JSON Schema, dont `https:api.dofusdb.fr` et un suffixe horaire `z` minuscule. Ajouter des cas négatifs communs aux deux validateurs.
3. **Diagnostics TOML.** Une erreur de syntaxe peut reproduire toute la ligne fautive, y compris des identifiants saisis par erreur. Masquer les valeurs sensibles tout en conservant la localisation de l’erreur.

Lors de la prochaine reprise, vérifier la version courante et le [changelog](../CHANGELOG.md). Actualiser ce document si les migrations, les résultats de vérification ou les priorités évoluent.
