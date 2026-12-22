# Frontend JellyTrack — SvelteKit

Le frontend livré est compilé avec SvelteKit 3 / Svelte 5 / TypeScript puis
embarqué dans le binaire Go. Node/npm servent uniquement à la compilation et aux
tests. Les trois Dockerfiles compilent ces sources avant le binaire ; le runtime
reste Go, sans serveur Node.

## Sources

- `src/document.html` : document de l'application, avec les styles historiques.
- `static/assets` : CSS, polices, icônes et traductions, sans anciens scripts.
- `src/lib/components` : structure, navigation, connexion, À propos, widgets du
  dashboard, comptes, sauvegardes, utilisateurs et paramètres Jellyfin/Médias/
  Sécurité en composants Svelte. Ces trois pages de paramètres ont une nouvelle
  présentation responsive ; elles ne suivent plus le rendu impératif historique.
- `src/lib/runtime/application.js` : session, routage et services partagés
  (`utils.js`, `overlays.js`, `charts.js` dans le même dossier).
- `src/lib/pages` : contrôleurs JavaScript d'une page chacun, le tableau de bord
  étant réparti dans les fichiers `dashboard*.js`. Ces modules historiques, compilés
  et chargés par SvelteKit, gardent les graphiques, filtres, télémétrie, profils,
  médias, Wrapped, autres paramètres et administration. Toutes les vues ne sont pas
  réécrites en templates Svelte.
- `src/lib/view-renderers.ts` : montage, actualisation et démontage des composants.
- `src/lib/runtime/modules.ts` : chargement différé des modules de pages.

Les droits, sessions, données et API restent gérés par Go.

## Compiler

Depuis la racine, Node 26 et les dépendances verrouillées :

```powershell
npm ci --prefix frontend
npm run check --prefix frontend
npm run build --prefix frontend
go build ./...
```

Le build produit `frontend/build` et installe le résultat dans `web/svelte`,
avec un manifeste SHA-256. Go embarque uniquement `web/svelte`. Les modules
`/_app` sont servis avec la même CSP stricte, gzip et revalidation que les assets
publics. Les modules inexistants renvoient 404.

```powershell
npm run dev --prefix frontend
```

Le développement écoute sur 127.0.0.1:5173 et transmet les API à un backend Go
sur 127.0.0.1:8080. Utiliser un backend et une base de test séparés.

## Validation

```powershell
npm run check --prefix frontend
npm run test:runtime --prefix frontend
npm run test:settings --prefix frontend
```

`test:runtime` vérifie les contrats d'API du runtime, sans réseau.
`test:settings` lance Chromium (Playwright) sur les pages Paramètres
Jellyfin, Médias et Sécurité : mobile et desktop, thèmes clair et sombre,
écritures et erreurs. Ses captures vont dans
`scratch/frontend-sveltekit-settings-qa`, ignoré par Git, et dans les artefacts CI.
Le parcours navigateur multi-serveur est couvert par
`scripts/security-qa/browser.cjs` (job CI `browser-security`).
