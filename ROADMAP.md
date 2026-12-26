# Roadmap JellyTrack (application + plugin Jellyfin)

Mise à jour : 26 décembre 2026. Base : application 3.4.0 (Go, et version Rust
complète dans `rust/`), plugin 2.2.2.0.

## Réalisé récemment

- **Version Rust** : 9 crates, mêmes API et mêmes bases que Go. Les réponses sont
  comparées entre SQLite et PostgreSQL à chaque passage de la CI
  ([architecture](rust/ARCHITECTURE.md), [mesures](rust/BENCHMARK.md)).
- **Préparation Emby et Plex** : contrat commun, registre, colonne `provider`. Aucun
  de ces deux serveurs n'est encore pris en charge
  ([guide](docs/MULTI_PROVIDER_ARCHITECTURE.md)).
- **Dates SQLite** (Go et Rust) : les filtres par période pouvaient perdre ou ajouter
  jusqu'à un jour, et le nettoyage pouvait fermer des lectures en cours. La migration
  012 corrige les lignes existantes.
- **CSP stricte** : `'unsafe-inline'` n'est plus autorisé pour les styles. Un contrôle
  de la CI refuse le retour d'un attribut `style`.
- **Interface** : noms et tailles des collections, onglets et filtres entièrement
  visibles sur mobile, boutons plus grands, Wrapped plus lisible.
- **Newsletter pour les utilisateurs standard** : fermée par défaut, à ouvrir dans
  Paramètres > Notifications (consulter, ou consulter et publier sur Discord).

## Reste à faire

**Choisir le moteur livré**

0. Les images publiées et Docker Compose utilisent encore Go. Avant de basculer sur
   Rust : l'essayer sur une instance réelle avec le plugin, puis décider si Go est
   conservé. Garder les deux oblige à corriger chaque bug deux fois.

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

**Gros chantiers frontend**

5. Migrer les derniers contrôleurs JavaScript compilés vers des composants
   Svelte natifs.

**Post-quantique, étape 2 (dépend de l'écosystème)**

6. Certificats ML-DSA ou hybrides quand navigateurs et AC publiques les
   accepteront.
7. Le plugin s'authentifie par clé partagée (scrypt côté serveur, déjà sûre
   face au quantique). ML-DSA seulement si une signature asymétrique devient
   utile.

## Hors périmètre

- Les jetons OIDC sont signés par le fournisseur d'identité ; JellyTrack ne
  choisit pas leur algorithme.
- Les groupes TLS du plugin dépendent de l'OS hôte de Jellyfin (OpenSSL 3.5+
  ou SChannel récent). .NET ne les expose pas.
