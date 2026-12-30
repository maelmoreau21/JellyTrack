# Frontend JellyTrack — SvelteKit

Le frontend livré est compilé avec SvelteKit 3 / Svelte 5 / TypeScript puis
embarqué dans le binaire Rust. Node/npm servent uniquement à la compilation et aux
tests. Le Dockerfile compile ces sources avant le binaire ; le runtime reste ce
binaire, sans serveur Node.

## Sources

- `src/document.html` : document de l'application, avec les styles historiques.
- `static/assets` : CSS, polices, icônes et traductions, sans anciens scripts.
  `utilities.css` contient les petites classes `u-…` qui remplacent les anciens styles
  en ligne.
- `src/lib/pages` : un composant Svelte par page (`Dashboard`, `History`, `Profile`,
  `Media`, `Admin`, `SettingsOperations`, `Newsletter`, `Wrapped`, `Setup`,
  `Maintenance`), compilé à part et chargé à la première visite. Le dossier contient
  aussi `chart.min.js` (Chart.js) et `navigation.js` (icônes et accès au menu).
- `src/lib/components` : structure, navigation, connexion, À propos, comptes,
  sauvegardes, utilisateurs et paramètres. Les sous-dossiers `dashboard`, `history`,
  `profile`, `media`, `admin`, `settings`, `newsletter` et `wrapped` contiennent les
  parties des pages ; `playback` est commun à l'historique et au profil.
- `src/lib/runtime/application.js` : session, routage et services partagés
  (`utils.js`, `overlays.svelte.ts`, `charts.js` dans le même dossier). `pageFor()` associe
  une adresse à son composant.
- `src/lib/runtime/app.ts` : type `App` des services que chaque page reçoit dans sa
  propriété `app`.
- `src/lib/runtime/chart-library.ts` : chargement différé de Chart.js.
- `src/lib/runtime/focus.ts` : `releaseFocus()`, à appeler avant de reconstruire un bloc
  `{#key}` qui peut contenir l'élément actif ; sinon le navigateur fait sauter la page.
- `src/lib/view-renderers.ts` : montage et démontage des composants.

Les droits, sessions, données et API restent gérés par le serveur Rust.

## Pas d'attribut `style`

La CSP bloque les attributs `style`, et `npm run test:runtime` échoue s'il en revient un.
Utiliser une classe ; pour une valeur calculée, une directive Svelte
`style:width={…}`.

## Compiler

Depuis la racine, Node 26 et les dépendances verrouillées :

```powershell
npm ci --prefix frontend
npm run check --prefix frontend
npm run build --prefix frontend
cargo build --manifest-path rust/Cargo.toml --release
```

Le build produit `frontend/build` et installe le résultat dans `web/svelte`,
avec un manifeste SHA-256. Le serveur embarque uniquement `web/svelte`. Les modules
`/_app` sont servis avec la même CSP stricte, gzip et revalidation que les assets
publics. Les modules inexistants renvoient 404.

```powershell
npm run dev --prefix frontend
```

Le développement écoute sur 127.0.0.1:5173 et transmet les API à un serveur JellyTrack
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
