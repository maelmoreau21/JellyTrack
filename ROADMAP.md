# Roadmap JellyTrack (application + plugin Jellyfin)

Mise à jour : 30 décembre 2026. Base : application 3.4.0 (Rust et SvelteKit),
plugin 2.2.2.0.

## Réalisé récemment

- **Import d'un ancien historique** : Paramètres > Sauvegardes ajoute les lectures de
  Playback Reporting (base ou `.tsv`) et de Jellystat (`.json` ou `.jsonl`). Un aperçu
  précède l'import, une lecture déjà enregistrée n'est pas comptée deux fois, et un
  import peut être annulé.
- **Chiffres plus justes** : le temps passé en pause avant de quitter ne compte plus,
  « 7 derniers jours » couvre 7 jours, et un titre n'est terminé que si sa fin a été
  atteinte (migration 014). Les seuils réglés dans Paramètres > Médias s'appliquent
  aussi aux graphiques.
- **Nouvelle interface** : le bleu nuit et le cyan d'origine, mieux rangés. Grandes images
  pour les lectures en cours et les fiches, affiches des titres les plus regardés, icône
  colorée par chiffre clé, menu rangé par thème, graphiques lisibles par les daltoniens.
  Couleurs, tailles et rayons viennent de jetons communs (`app.css`, `components.css`).
- **Écrans allégés** : tableau de bord recentré sur l'essentiel, page Santé sans
  répétition, page « introuvable », et textes et styles inutilisés retirés.
- **Serveur entièrement en Rust** : le code Go est retiré. Mêmes adresses, mêmes
  réglages, même base et mêmes sauvegardes. Les réponses sont comparées entre SQLite
  et PostgreSQL à chaque passage de la CI ([architecture](rust/ARCHITECTURE.md),
  [mesures](rust/BENCHMARK.md)). Une seule image Docker, avec une variante distroless.
- **Préparation Emby et Plex** : contrat commun, registre, colonne `provider`. Aucun
  de ces deux serveurs n'est encore pris en charge
  ([guide](docs/MULTI_PROVIDER_ARCHITECTURE.md)).
- **Dates SQLite** : les filtres par période pouvaient perdre ou ajouter
  jusqu'à un jour, et le nettoyage pouvait fermer des lectures en cours. La migration
  012 corrige les lignes existantes.
- **CSP stricte** : `'unsafe-inline'` n'est plus autorisé pour les styles. Un contrôle
  de la CI refuse le retour d'un attribut `style`.
- **Interface** : noms et tailles des collections, onglets et filtres entièrement
  visibles sur mobile, boutons plus grands, Wrapped plus lisible.
- **Pages en Svelte** : toutes les pages sont des composants Svelte, avec la même
  apparence et le même comportement. L'onglet « Analyses approfondies » du tableau de
  bord, qui n'affichait plus qu'une erreur, fonctionne de nouveau.
- **Newsletter pour les utilisateurs standard** : fermée par défaut, à ouvrir dans
  Paramètres > Notifications (consulter, ou consulter et publier sur Discord).

## Reste à faire

**Avant la prochaine publication**

0. Essayer l'image Rust sur une instance réelle avec le plugin : elle n'a été vérifiée
   qu'avec des serveurs Jellyfin simulés, et les images déjà publiées sont en Go.

**Dépendances**

- `chrono` et `chrono-tz` ne sont plus maintenus (RUSTSEC-2026-0543 et 0555). Aucune
  faille connue ; prévoir leur remplacement, par exemple par `jiff`.

**Emby et Plex**

1. Écrire les adaptateurs en suivant le guide ; il liste les appels encore propres à
   Jellyfin.

**Demande une décision ou un accès**

2. Publier : pousser les deux dépôts déclenche la release du plugin 2.2.2.0
   et les images signées.
3. Mesurer CPU et RAM sur une instance réelle (50 à 70 Mo signalés, non
   expliqués). Nécessite l'accès à l'instance de production.
4. Tests d'intégration Jellyfin 12.4 et OIDC réels en CI (PostgreSQL est
   couvert) : choisir un fournisseur OIDC de test (Authentik ou Keycloak) et
   un jeu de données Jellyfin.

**Post-quantique, étape 2 (dépend de l'écosystème)**

5. Certificats ML-DSA ou hybrides quand navigateurs et AC publiques les
   accepteront.
6. Le plugin s'authentifie par clé partagée (scrypt côté serveur, déjà sûre
   face au quantique). ML-DSA seulement si une signature asymétrique devient
   utile.

## Hors périmètre

- Les jetons OIDC sont signés par le fournisseur d'identité ; JellyTrack ne
  choisit pas leur algorithme.
- Les groupes TLS du plugin dépendent de l'OS hôte de Jellyfin (OpenSSL 3.5+
  ou SChannel récent). .NET ne les expose pas.
