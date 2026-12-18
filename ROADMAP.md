# Roadmap JellyTrack (application + plugin Jellyfin)

Mise à jour : 18 décembre 2026. Base : application 3.4.0, plugin 2.2.2.0.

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
