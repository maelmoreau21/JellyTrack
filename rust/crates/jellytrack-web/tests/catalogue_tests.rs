//! Catalogue figures: families, libraries, rankings and credits must count each title and
//! each playback once, for the selected servers and the signed-in person only.

#![allow(clippy::unwrap_used, clippy::panic)]

#[path = "support/client.rs"]
mod client;

use axum::Router;
use axum::http::StatusCode;
use axum::routing::get;
use serde_json::{Value, json};

use client::{Client, admin, pluck, serve, viewer};

const ALL_FOLDERS: &str = r#"{"Id":"ju","Policy":{"EnableAllFolders":true}}"#;

async fn read(client: &Client, uri: &str) -> Value {
    let (status, answer) = client.get(&admin(), uri).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {answer}");
    answer
}

/// Lists one field of every entry, in the order of the answer.
fn column(list: &Value, field: &str) -> Vec<Value> {
    let entries = list
        .as_array()
        .unwrap_or_else(|| panic!("not a list: {list}"));
    entries.iter().map(|entry| entry[field].clone()).collect()
}

/// A series, a film and an album watched by two people of server `a`; `b` reuses the IDs.
async fn seed_families(client: &Client, url: &str) {
    let servers = format!(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('a','ja','A','{url}','key'),('b','jb','B','http://b',NULL)"#
    );
    client
        .run(&[
            &servers,
            r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','a','ju','User'),('other','a','jo','Someone'),('ub','b','ju','User B')"#,
            r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","libraryName","parentId","resolution","durationMs","size","artist","dateAdded") VALUES
                ('series','a','js','Series','Series','TV',NULL,NULL,NULL,NULL,NULL,'2026-10-01T00:00:00Z'),
                ('season','a','jseason','Season 1','Season','TV','js',NULL,NULL,NULL,NULL,NULL),
                ('episode','a','je','Episode 1','Episode','TV','jseason','1080p',1200000,1000,NULL,'2026-10-02T00:00:00Z'),
                ('movie','a','jm','Movie','Movie','Films',NULL,'4K',3600000,5000,NULL,'2026-10-04T00:00:00Z'),
                ('album','a','jalbum','Album','MusicAlbum','Music',NULL,NULL,NULL,NULL,'Artist','2026-10-03T00:00:00Z'),
                ('track','a','jtrack','Track','Audio','Music','jalbum',NULL,180000,1000,'Artist','2026-10-05T00:00:00Z'),
                ('book','a','jbook','Livre audio','AudioBook','Livres',NULL,NULL,NULL,NULL,NULL,'2026-10-06T00:00:00Z'),
                ('foreign','b','js','Other Series','Series','TV',NULL,NULL,NULL,7000,NULL,'2026-10-07T00:00:00Z')"#,
            r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched","startedAt","endedAt","pauseCount") VALUES
                ('p1','a','u','episode','DirectPlay',600,'2026-10-01T10:00:00Z','2026-10-01T10:10:00Z',2),
                ('p2','a','other','episode','Transcode',1200,'2026-10-02T10:00:00Z','2026-10-02T10:20:00Z',1),
                ('zap','a','u','episode','DirectPlay',9,'2026-10-02T11:00:00Z','2026-10-02T11:00:09Z',0),
                ('music','a','u','track','DirectPlay',120,'2026-10-02T10:00:00Z','2026-10-02T10:02:00Z',0),
                ('film','a','u','movie','DirectPlay',1200,'2026-10-02T10:00:00Z','2026-10-02T10:20:00Z',0),
                ('nobody','a',NULL,'movie','DirectPlay',1200,'2026-10-03T10:00:00Z','2026-10-03T10:20:00Z',3)"#,
            r#"INSERT INTO "TelemetryEvent"("id","serverId","playbackId","eventType","positionMs") VALUES('mine','a','p1','pause',5000),('theirs','a','p2','pause',2000),('nobodys','a','nobody','pause',5000)"#,
        ])
        .await;
}

#[tokio::test]
async fn a_family_adds_up_its_children_and_shows_only_your_own_viewing() {
    for client in Client::each_database().await {
        let url = serve(Router::new().route("/Users/ju", get(|| async { ALL_FOLDERS }))).await;
        seed_families(&client, &url).await;
        let user = viewer("User", "a", "ju");

        for (who, plays, watched) in [(&admin(), 2, 1_800_000), (&user, 1, 600_000)] {
            let (_, list) = client
                .get(who, "/api/media?parents=true&servers=a&resolution=1080p")
                .await;
            assert_eq!(list["total"], 1, "{list}");
            let series = &list["items"][0];
            assert_eq!(
                (&series["id"], &series["displayResolution"]),
                (&json!("series"), &json!("1080p"))
            );
            assert_eq!(
                (series["plays"].as_f64(), series["watchTimeMs"].as_f64()),
                (Some(f64::from(plays)), Some(f64::from(watched)))
            );

            let (_, detail) = client.get(who, "/api/media/series?servers=a").await;
            assert_eq!(detail["totalPlays"], plays, "{detail}");
            assert_eq!(detail["totalDurationMs"].as_f64(), Some(f64::from(watched)));
            for list in ["viewers", "telemetry", "history"] {
                let count = detail[list].as_array().unwrap().len();
                assert_eq!(count, usize::try_from(plays).unwrap(), "{list}: {detail}");
            }
        }
        let (_, own) = client.get(&user, "/api/media/series?servers=a").await;
        assert_eq!(own["pauseCount"], 2);
        for uri in [
            "/api/media/series",
            "/api/media/popular",
            "/api/media/episode",
        ] {
            let (status, answer) = client.get(&user, uri).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            assert!(!answer.to_string().contains("Someone"), "{uri}: {answer}");
        }

        let episode = read(&client, "/api/media/episode").await;
        assert_eq!(pluck(&episode["hierarchy"], "id"), ["season", "series"]);
        // A session whose viewer was deleted still counts.
        let movie = read(&client, "/api/media/movie").await;
        assert_eq!(
            (&movie["totalPlays"], &movie["pauseCount"]),
            (&json!(2), &json!(3))
        );
        assert_eq!(movie["history"].as_array().unwrap().len(), 2);
        assert_eq!(movie["telemetry"].as_array().unwrap().len(), 1);

        // The first part of the page has the same figures, without the heavy lists.
        let overview = read(&client, "/api/media/movie?part=overview").await;
        for field in [
            "id",
            "title",
            "children",
            "plays",
            "totalPlays",
            "totalDurationMs",
            "pauseCount",
        ] {
            assert_eq!(movie[field], overview[field], "{field}");
        }
        for heavy in [
            "history",
            "telemetry",
            "behavior",
            "counterTimeline",
            "viewers",
        ] {
            assert!(overview.get(heavy).is_none(), "{heavy}");
        }
        client.tdb.close().await.unwrap();
    }
}

#[tokio::test]
async fn recent_titles_are_grouped_paged_and_sorted() {
    for client in Client::each_database().await {
        seed_families(&client, "http://a").await;
        for (query, total, id, plays) in [
            (
                "groupSeries=true&groupAlbums=true&type=music&sortBy=added",
                1,
                "album",
                1,
            ),
            ("type=Audio&sortBy=added", 2, "track", 1),
            ("groupAlbums=true&type=AudioBook&sortBy=added", 1, "book", 0),
            (
                "groupSeries=true&sortBy=added&type=Series&limit=1",
                1,
                "series",
                2,
            ),
            ("sortBy=added&type=Episode&limit=1", 1, "episode", 2),
            // Past the end, the last page is shown.
            ("parents=true&sortBy=plays&limit=1&page=200", 3, "album", 1),
        ] {
            let list = read(&client, &format!("/api/media?servers=a&{query}")).await;
            assert_eq!(list["total"], total, "{query}: {list}");
            let first = &list["items"][0];
            assert_eq!(
                (&first["id"], &first["plays"]),
                (&json!(id), &json!(plays)),
                "{query}"
            );
        }

        client
            .run(&[
                r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","libraryName","resolution","durationMs") VALUES('direct','b','d','Direct','Movie','Films','720p',9000000),('transcode','b','t','Transcode','Movie','Films','4K',1000000)"#,
                r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","durationWatched","playMethod") VALUES('dp','b','ub','direct',60,'DirectPlay'),('tr','b','ub','transcode',1200,'Transcode')"#,
            ])
            .await;
        for (sort, first) in [
            ("quality", "direct"),
            ("duration", "transcode"),
            ("runtime", "direct"),
            ("resolution", "transcode"),
        ] {
            let uri = format!("/api/media?servers=b&type=Movie&sortBy={sort}");
            assert_eq!(read(&client, &uri).await["items"][0]["id"], first, "{sort}");
        }

        // The track has no library of its own: it follows its album.
        client
            .run(&[r#"UPDATE "Media" SET "libraryName"=NULL WHERE "id"='track'"#])
            .await;
        let history = read(&client, "/api/history?days=all&library=Music").await;
        assert_eq!(pluck(&history["items"], "id"), ["music"]);
        client.tdb.close().await.unwrap();
    }
}

#[tokio::test]
async fn libraries_with_the_same_meaning_are_merged_and_stay_scoped() {
    for client in Client::each_database().await {
        client
            .run(&[
                r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('a','ja','A','http://a'),('b','jb','B','http://b')"#,
                r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","libraryName","collectionType","size","durationMs","dateAdded") VALUES
                    ('film-a','a','shared','Film A','Movie','Films','movies',10,1000,'2026-10-01T00:00:00Z'),
                    ('film-b','b','shared','Film B','Movie','Movies','movies',20,2000,'2026-10-02T00:00:00Z'),
                    ('film-extra','b','extra','Extra','Movie','Autre','movies',99,99000,'2026-10-03T00:00:00Z'),
                    ('album-a','a','album','Album A','MusicAlbum','Musique','music',0,0,'2026-10-01T00:00:00Z'),
                    ('album-b','b','album','Album B','MusicAlbum','Music','music',0,0,'2026-10-02T00:00:00Z'),
                    ('track-a','a','track','Track','Audio','Musique','music',5,500,'2026-10-01T00:00:00Z'),
                    ('box','a','box','Box','BoxSet','Collections','boxsets',999,99999,'2026-10-01T00:00:00Z'),
                    ('orphan','b','episode','Unwatched orphan','Episode','TV Shows','tvshows',1,1000,'2026-10-01T00:00:00Z'),
                    ('no-library','a','none','Unassigned','Movie',NULL,NULL,1000,NULL,NULL),
                    ('empty-library','a','empty','Empty library','Movie','',NULL,1000,NULL,NULL)"#,
                r#"INSERT INTO "PlaybackHistory"("id","serverId","mediaId","durationWatched","playMethod") VALUES('pa','a','film-a',60,'DirectPlay'),('pb','b','film-b',120,'DirectPlay'),('pb2','b','film-b',120,'DirectPlay'),('pt','a','track-a',120,'DirectPlay')"#,
            ])
            .await;

        let all = read(&client, "/api/media/collections").await;
        assert_eq!(all["collections"].as_array().unwrap().len(), 3, "{all}");
        let group = |key: &str| {
            let groups = all["collections"].as_array().unwrap().iter();
            groups.clone().find(|group| group["key"] == key).unwrap()
        };
        let films = group("movies");
        assert_eq!(
            (
                &films["name"],
                films["totalItems"].as_f64(),
                films["sizeBytes"].as_f64()
            ),
            (&json!("Films"), Some(2.0), Some(30.0))
        );
        assert_eq!(
            (&films["topItem"]["id"], &films["lastAdded"]["id"]),
            (&json!("film-b"), &json!("film-b"))
        );
        let music = group("music");
        assert_eq!(
            (&music["name"], music["totalItems"].as_f64()),
            (&json!("Musique"), Some(1.0))
        );
        assert_eq!(
            (music["albumCount"].as_f64(), music["trackCount"].as_f64()),
            (Some(2.0), Some(1.0))
        );
        assert_eq!(music["topItem"]["id"], "track-a");

        let first = read(&client, "/api/media/collections?part=overview").await;
        assert_eq!(first["totals"], all["totals"]);
        assert!(!first.to_string().contains("topItem"), "{first}");

        let scopes: String =
            url::form_urlencoded::byte_serialize(films["scopes"].to_string().as_bytes()).collect();
        for (query, ids) in [
            (format!("libraryScopes={scopes}"), vec!["film-a", "film-b"]),
            (format!("servers=a&libraryScopes={scopes}"), vec!["film-a"]),
            ("libraryScopes=malformed".to_owned(), vec![]),
        ] {
            let list = read(&client, &format!("/api/media?parents=true&{query}")).await;
            assert_eq!(pluck(&list["items"], "id"), ids, "{query}");
        }
        let one = read(&client, "/api/media/collections?servers=a").await;
        assert_eq!(pluck(&one["collections"], "key"), ["movies", "music"]);
        for collection in one["collections"].as_array().unwrap() {
            assert_eq!(pluck(&collection["scopes"], "serverId"), ["a"]);
        }

        // Every server switched off: the filter still offers them all.
        client
            .run(&[r#"UPDATE "Server" SET "isActive"=FALSE"#])
            .await;
        let options = read(&client, "/api/media/server-options").await;
        assert_eq!(pluck(&options["servers"], "id"), ["a", "b"]);
        assert!(!options.to_string().contains("http://"), "{options}");
        client
            .run(&[r#"UPDATE "Server" SET "isActive"=TRUE WHERE "id"='b'"#])
            .await;
        let options = read(&client, "/api/media/server-options").await;
        assert_eq!(pluck(&options["servers"], "id"), ["b"]);
        client.tdb.close().await.unwrap();
    }
}

#[tokio::test]
async fn credits_count_titles_in_the_catalogue_and_plays_on_the_dashboard() {
    let client = Client::sqlite().await;
    client
        .run(&[
            r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','jf','Server','http://s'),('other','jo','Other','http://o')"#,
            r#"INSERT INTO "GlobalSettings"("id","excludedLibraries") VALUES('global','["Hidden"]')"#,
            r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s','ju','User')"#,
            r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","libraryName","parentId","directors","actors","studios") VALUES
                ('movie','s','jm','Movie','Movie','Films',NULL,'["Shared"]','["Actor"]','["Studio"]'),
                ('series','s','js','Series','Series','TV',NULL,'["Series Director"]','["Actor"]','["Studio"]'),
                ('season','s','jseason','Season','Season','TV','js','[]','[]','[]'),
                ('episode','s','je','Episode','Episode','TV','jseason','[]','[]','[]'),
                ('hidden','s','jh','Hidden','Movie','Hidden',NULL,'["Hidden"]','["Hidden"]','["Hidden"]'),
                ('foreign','other','js','Foreign','Series','TV',NULL,'["Shared"]','["Foreign"]','[]')"#,
            r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched") VALUES('p1','s','u','movie','DirectPlay',120),('p2','s','u','movie','DirectPlay',120),('p3','s','u','episode','DirectPlay',600)"#,
        ])
        .await;
    let credit = |name: &str, count: i64| json!({ "name": name, "count": count });

    let one = read(
        &client,
        "/api/stats/deep?catalogue=true&servers=s&timeRange=custom",
    )
    .await;
    assert_eq!(
        one,
        json!({
            "topDirectors": [credit("Series Director", 1), credit("Shared", 1)],
            "topActors": [credit("Actor", 2)],
            "topStudios": [credit("Studio", 2)],
        })
    );
    let both = read(&client, "/api/stats/deep?catalogue=true&servers=s,other").await;
    assert_eq!(both["topDirectors"][0], credit("Shared", 2));
    let none = read(&client, "/api/stats/deep?catalogue=true&servers=missing").await;
    assert_eq!(none["topDirectors"], json!([]));

    // A watched episode carries the credits of its series.
    let watched = read(&client, "/api/stats/deep?timeRange=all&servers=s").await;
    assert_eq!(
        watched["topDirectors"],
        json!([credit("Shared", 2), credit("Series Director", 1)])
    );
    let popular = read(&client, "/api/media/popular?servers=s").await;
    assert_eq!(
        pluck(&popular["directors"], "name"),
        ["Series Director", "Shared"]
    );
    assert_eq!(pluck(&popular["actors"], "name"), ["Actor"]);

    client
        .run(&[r#"UPDATE "Media" SET "directors"='["L","K","J","I","H","G","F","E","D","C","B","A"]' WHERE "id"='movie'"#])
        .await;
    let many = read(&client, "/api/stats/deep?catalogue=true&servers=s").await;
    let first_ten: Vec<Value> = "ABCDEFGHIJ"
        .chars()
        .map(|name| json!(name.to_string()))
        .collect();
    assert_eq!(column(&many["topDirectors"], "name"), first_ten);
}

#[tokio::test]
async fn rankings_and_large_catalogues_keep_their_real_counts() {
    let client = Client::sqlite().await;
    client
        .run(&[
            r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','js','S','http://s')"#,
            r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s','ju','User')"#,
            r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","libraryName") VALUES('album','s','jalbum','Album','MusicAlbum','Music')"#,
            r#"WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<6) INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","libraryName","parentId") SELECT 'track'||x,'s','jt'||x,'Track '||x,'Audio','Music','jalbum' FROM n"#,
            r#"WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<6), k(y) AS (SELECT 1 UNION ALL SELECT y+1 FROM k WHERE y<6) INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched") SELECT 't'||x||'-'||y,'s','u','track'||x,'DirectPlay',120 FROM n,k WHERE y<=7-x"#,
            r#"WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<1500) INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","libraryName") SELECT 'series'||x,'s','js'||x,'Series '||x,'Series','TV' FROM n"#,
            r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","libraryName","parentId") SELECT 'season-'||"id",'s','j-season-'||"id",'Season','Season','TV',"jellyfinMediaId" FROM "Media" WHERE "type"='Series'"#,
            r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","libraryName","parentId") SELECT 'episode-'||"id",'s','j-episode-'||"id",'Episode','Episode','TV',"id" FROM "Media" WHERE "type"='Season'"#,
            r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched") SELECT 'p-'||"id",'s','u',"id",'DirectPlay',600 FROM "Media" WHERE "type"='Episode'"#,
        ])
        .await;

    let popular = read(&client, "/api/media/popular").await;
    let tracks = ["track1", "track2", "track3", "track4", "track5"].map(|id| json!(id));
    assert_eq!(column(&popular["music"], "id"), tracks);
    assert_eq!(popular["music"][0]["plays"], 6);
    assert_eq!(pluck(&popular["musicAlbums"], "id"), ["album"]);

    let list = read(
        &client,
        "/api/media?parents=true&type=Series&sortBy=added&limit=40",
    )
    .await;
    assert_eq!(list["total"], 1500);
    assert_eq!(column(&list["items"], "plays"), vec![json!(1); 40]);
    assert_eq!(
        column(&list["items"], "watchTimeMs"),
        vec![json!(600_000); 40]
    );
}
