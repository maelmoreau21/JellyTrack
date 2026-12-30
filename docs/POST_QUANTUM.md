# Chiffrement post-quantique

JellyTrack chiffre tous ses échanges réseau en TLS 1.3 avec un échange de clés
hybride **X25519MLKEM768** (ML-KEM, FIPS 203, combiné à X25519). L'hybride garde
la sécurité classique si ML-KEM était un jour cassé, et protège le trafic
enregistré aujourd'hui contre un futur ordinateur quantique (« harvest now,
decrypt later »).

## Mode strict (par défaut)

`PQ_STRICT=true` : tout pair TLS qui ne sait pas négocier un groupe ML-KEM est
refusé, en entrée comme en sortie. `PQ_STRICT=false` autorise temporairement
un repli classique (journalisé au démarrage).

Groupes acceptés : `X25519MLKEM768`, `SecP256r1MLKEM768`, `SecP384r1MLKEM1024`.

| Flux | Où c'est appliqué |
| --- | --- |
| Navigateur → JellyTrack | HTTPS natif (`TLS_CERT_FILE`/`TLS_KEY_FILE`) ou reverse proxy (voir plus bas) |
| Plugin Jellyfin → JellyTrack | Plugin en TLS 1.3 uniquement ; le serveur refuse les groupes classiques |
| JellyTrack → Jellyfin, OIDC, Discord | Fournisseur TLS du processus, installé au démarrage par `jellytrack-cli` |
| JellyTrack → PostgreSQL distant | `jellytrack-db/src/postgres_tls.rs`, au démarrage (voir plus bas) |

Le chiffrement symétrique (AES-256-GCM des sauvegardes, suites TLS 1.3) et les
hachages (bcrypt, scrypt, HMAC-SHA-256) résistent déjà à l'ordinateur
quantique à ces tailles de clé.

## HTTPS natif

```env
TLS_CERT_FILE=/data/tls/fullchain.pem
TLS_KEY_FILE=/data/tls/privkey.pem
JELLYTRACK_URL=https://jellytrack.example.com
```

Les deux variables vont ensemble ; une seule est une erreur de démarrage.

## Derrière un reverse proxy

Le proxy termine le TLS du navigateur : c'est lui qui doit proposer ML-KEM.

- **Caddy 2.10+** : `tls { curves x25519mlkem768 }`
- **nginx + OpenSSL 3.5+** : `ssl_protocols TLSv1.3; ssl_ecdh_curve X25519MLKEM768;`
- **Traefik 3.x** : options TLS `minVersion: VersionTLS13`, `curvePreferences: [X25519MLKEM768]`

Entre le proxy et JellyTrack, gardez un réseau Docker privé ou activez le HTTPS
natif.

## PostgreSQL distant

Utilisez `sslmode=verify-full`. Côté serveur (PostgreSQL 18, OpenSSL 3.5+) :

```conf
ssl = on
ssl_min_protocol_version = 'TLSv1.3'
ssl_groups = 'X25519MLKEM768:X25519'
```

Avec `sslmode=prefer` (défaut) ou `disable`, la connexion peut être en clair :
acceptable seulement sur le réseau Docker interne. Un avertissement est
journalisé au démarrage.

JellyTrack vérifie, avant d'ouvrir la base, que le serveur accepte une
poignée de main limitée à ML-KEM, et refuse de démarrer sinon. Les connexions
suivantes proposent ML-KEM en premier, mais `sqlx` ne permet pas de contrôler le
groupe retenu : gardez `X25519MLKEM768` en tête de `ssl_groups`.

## Plugin Jellyfin

.NET ne permet pas de choisir les groupes TLS : c'est la pile du système qui
propose ML-KEM. Il faut un hôte Jellyfin avec OpenSSL 3.5+ (Debian 13, Ubuntu
25.10+, image Docker officielle récente) ou une version de Windows dont SChannel
gère ML-KEM. Avec une URL `https://`, le serveur JellyTrack en mode strict
refuse un plugin qui ne négocie pas ML-KEM.

## Vérifier

Admin > Santé du plugin > Connexion > **Chiffrement** affiche le transport du
dernier heartbeat : *Post-quantique* (avec le groupe négocié), *Classique*,
*HTTPS via proxy* (le proxy doit appliquer ML-KEM lui-même) ou *Non chiffré*.

## Limites connues

- **Authentification** : les certificats restent signés en RSA/ECDSA. Les
  certificats ML-DSA ne sont pas encore reconnus par les navigateurs et les AC
  publiques. Un attaquant quantique *futur* ne peut pas déchiffrer le trafic
  enregistré, mais l'usurpation d'un serveur exigera des certificats
  post-quantiques quand ils seront disponibles.
- **HTTP en clair** : une URL `http://` (par exemple `http://jellyfin:8096` sur
  le réseau Docker) n'est pas chiffrée du tout. Elle reste permise vers une
  adresse privée (Docker, LAN, boucle locale) ; vers une adresse publique elle
  est refusée tant que `REQUIRE_TLS_UPSTREAM=true` (défaut).
- **Jetons OIDC** : signés par votre fournisseur d'identité (RS256/ES256) ;
  JellyTrack ne choisit pas cet algorithme.
