# Roadmap JellyTrack (application + plugin Jellyfin)

Mise à jour : 6 décembre 2026. Base : application 3.3.0, plugin 2.2.2.0.

Chaque point vient d'un constat dans le code ou dans `DEV_STATE.md` et
`docs/runtime-regressions/README.md`.

## Fait le 6 décembre 2026

**Dépendances et chaîne de build**

- Go 1.27.4, `golang.org/x/crypto` 0.60.0, `maxminddb-golang` v2.9.1
  (migration depuis la v1), Node 26, Alpine 3.25, distroless Debian 13,
  `xunit.runner.visualstudio` 4.0.2, GitHub Actions à jour (deux dépôts).
- Images de base épinglées par digest dans les trois Dockerfiles.
- Dependabot pour Go, npm, NuGet, Docker, Compose et Actions.
- Workflow `security.yml` : govulncheck, `npm audit`, poignées de main TLS
  post-quantiques ; chaque push et chaque lundi. Plugin : échec de la CI sur
  un paquet NuGet vulnérable, scan hebdomadaire.
- Publication Docker : SBOM SPDX, signature cosign sans clé et attestation
  du SBOM, attachées au digest.
- Assets frontend régénérés (leurs empreintes ne correspondaient plus).
- PostgreSQL 19.0 validé (suite Go complète et TLS post-quantique) et ajouté
  à la CI ; le compose reste sur 18, procédure de migration dans le README.
- `.gitattributes` : les assets embarqués gardent leurs octets exacts sous
  Windows (`core.autocrlf` cassait le test d'empreintes).

**Post-quantique** (détails : [docs/POST_QUANTUM.md](docs/POST_QUANTUM.md))

- TLS 1.3 + X25519MLKEM768 sur tous les flux, mode strict par défaut
  (`PQ_STRICT`), HTTPS natif optionnel (`TLS_CERT_FILE`, `TLS_KEY_FILE`).
- PostgreSQL : politique appliquée à chaque tentative TLS, testée contre de
  vrais serveurs PostgreSQL 18 (ML-KEM négocié ; serveur classique refusé).
  Job CI `postgres-post-quantum-tls`.
- `REQUIRE_TLS_UPSTREAM` (défaut `true`) : `http://` refusé vers une adresse
  publique, permis sur réseau privé.
- Admin > Santé du plugin : badge *Chiffrement* (post-quantique, classique,
  proxy, non chiffré) issu du dernier heartbeat, traduit en 11 langues.
- Plugin 2.2.2.0 prêt à publier : TLS 1.3 uniquement, changelog,
  `meta.json` et `build.yaml` à jour. `manifest.json` est régénéré par la CI
  de release.

**Robustesse**

- Sauvegardes chiffrées v2 : identifiant de clé, rotation via
  `BACKUP_ENCRYPTION_PREVIOUS_KEYS`, commande `jellytrack reencrypt-backup`.
  Les archives v1 restent lisibles.
- Frontend : le délai couvre désormais le corps JSON (30 s en lecture) et les
  mutations ont leur propre délai (120 s).
- `main.go` en double à la racine supprimé (son test existait déjà dans
  `cmd/jellytrack`).
- Doc d'agent du plugin corrigée : contrat Go, `net10.0`, Jellyfin 12.4,
  clés `jts4`.

## Reste à faire

**Demande une décision ou un accès**

1. Publier : pousser les deux dépôts déclenche la release du plugin 2.2.2.0
   et les images signées.
2. Mesurer CPU et RAM sur une instance réelle (50 à 70 Mo signalés, non
   expliqués). Nécessite l'accès à l'instance de production.
3. Tests d'intégration Jellyfin 12.4 et OIDC réels en CI (PostgreSQL est
   couvert) : choisir un fournisseur OIDC de test (Authentik ou Keycloak) et
   un jeu de données Jellyfin.

**Gros chantiers frontend**

4. Retirer `'unsafe-inline'` de `style-src` dans la CSP : il faut d'abord
   remplacer les styles en ligne des contrôleurs compilés et de Chart.js par
   des classes. Changement visuel large, à faire avec la suite de parité
   pixel.
5. Parité restante : collections (regroupement, noms fantômes), Wrapped et
   filtres utilisateurs sur mobile, densité des styles.
6. Newsletter Discord pour les rôles standard, derrière une permission
   explicite.
7. Migrer les derniers contrôleurs JavaScript compilés vers des composants
   Svelte natifs.

**Post-quantique, étape 2 (dépend de l'écosystème)**

8. Certificats ML-DSA ou hybrides quand navigateurs et AC publiques les
   accepteront.
9. Le plugin s'authentifie par clé partagée (scrypt côté serveur, déjà sûre
   face au quantique). ML-DSA seulement si une signature asymétrique devient
   utile.

## Hors périmètre

- Les jetons OIDC sont signés par le fournisseur d'identité ; JellyTrack ne
  choisit pas leur algorithme.
- Les groupes TLS du plugin dépendent de l'OS hôte de Jellyfin (OpenSSL 3.5+
  ou SChannel récent). .NET ne les expose pas.
