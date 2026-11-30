//! Sync scenarios with several virtual devices sharing one server.

use std::collections::HashMap;

use kaizen_domain::{EntityKind, Id, Task, new_id};
use kaizen_store::{Author, Store};
use kaizen_sync::{Mutation, MutationStatus, Record};
use serde_json::json;
use uuid::Uuid;

/// A device with a local copy of the user's records.
struct Device {
    author: Author,
    since: u64,
    local: HashMap<Id, Record>,
}

impl Device {
    fn new(user_id: Uuid) -> Self {
        Self {
            author: Author {
                user_id,
                device_id: Some(Uuid::now_v7()),
            },
            since: 0,
            local: HashMap::new(),
        }
    }

    async fn pull(&mut self, store: &Store) {
        loop {
            let page = store
                .pull(self.author.user_id, self.since, 2)
                .await
                .unwrap();
            for r in page.records {
                self.local.insert(r.id, r);
            }
            self.since = page.next_since;
            if !page.has_more {
                break;
            }
        }
    }

    fn version(&self, id: Id) -> u64 {
        self.local.get(&id).map_or(0, |r| r.version)
    }

    fn title(&self, id: Id) -> Option<String> {
        self.local
            .get(&id)
            .and_then(|r| r.decode::<Task>())
            .map(|t| t.title)
    }
}

async fn setup() -> (Store, Uuid) {
    let store = Store::in_memory().await.unwrap();
    let user = store
        .create_user("me@example.com", "h", None, true)
        .await
        .unwrap();
    (store, user.id)
}

fn task(title: &str) -> serde_json::Value {
    json!({ "title": title })
}

#[tokio::test]
async fn create_on_one_device_reaches_the_other() {
    let (store, user) = setup().await;
    let (mut phone, mut laptop) = (Device::new(user), Device::new(user));
    let id = new_id();

    let r = store
        .push(
            phone.author,
            &[Mutation::upsert(EntityKind::Task, id, 0, task("Buy milk"))],
        )
        .await
        .unwrap();
    assert_eq!(r[0].status, MutationStatus::Applied);
    assert_eq!(r[0].record.as_ref().unwrap().version, 1);

    laptop.pull(&store).await;
    assert_eq!(laptop.title(id).as_deref(), Some("Buy milk"));
    phone.pull(&store).await;
    assert_eq!(phone.since, laptop.since);
}

#[tokio::test]
async fn stale_edit_is_a_conflict_with_the_server_copy() {
    let (store, user) = setup().await;
    let (mut phone, mut laptop) = (Device::new(user), Device::new(user));
    let id = new_id();
    store
        .push(
            phone.author,
            &[Mutation::upsert(EntityKind::Task, id, 0, task("v1"))],
        )
        .await
        .unwrap();
    phone.pull(&store).await;
    laptop.pull(&store).await;

    // Both edit version 1; the phone wins the race.
    let ok = store
        .push(
            phone.author,
            &[Mutation::upsert(
                EntityKind::Task,
                id,
                phone.version(id),
                task("phone"),
            )],
        )
        .await
        .unwrap();
    assert_eq!(ok[0].status, MutationStatus::Applied);
    let late = store
        .push(
            laptop.author,
            &[Mutation::upsert(
                EntityKind::Task,
                id,
                laptop.version(id),
                task("laptop"),
            )],
        )
        .await
        .unwrap();
    assert_eq!(late[0].status, MutationStatus::Conflict);
    let server = late[0].record.as_ref().unwrap();
    assert_eq!(server.version, 2);
    assert_eq!(server.decode::<Task>().unwrap().title, "phone");

    // The laptop rebases on the server copy and retries.
    let retry = store
        .push(
            laptop.author,
            &[Mutation::upsert(
                EntityKind::Task,
                id,
                server.version,
                task("merged"),
            )],
        )
        .await
        .unwrap();
    assert_eq!(retry[0].status, MutationStatus::Applied);
    phone.pull(&store).await;
    assert_eq!(phone.title(id).as_deref(), Some("merged"));
    assert_eq!(phone.version(id), 3);
}

#[tokio::test]
async fn identical_edit_is_not_a_conflict() {
    let (store, user) = setup().await;
    let id = new_id();
    let a = Author {
        user_id: user,
        device_id: None,
    };
    store
        .push(a, &[Mutation::upsert(EntityKind::Task, id, 0, task("x"))])
        .await
        .unwrap();
    store
        .push(a, &[Mutation::upsert(EntityKind::Task, id, 1, task("y"))])
        .await
        .unwrap();
    // Based on version 1, but the result is already what the server has.
    let r = store
        .push(a, &[Mutation::upsert(EntityKind::Task, id, 1, task("y"))])
        .await
        .unwrap();
    assert_eq!(r[0].status, MutationStatus::Applied);
    assert_eq!(r[0].record.as_ref().unwrap().version, 2, "no extra write");
}

#[tokio::test]
async fn deletes_sync_as_tombstones() {
    let (store, user) = setup().await;
    let (mut phone, mut laptop) = (Device::new(user), Device::new(user));
    let id = new_id();
    store
        .push(
            phone.author,
            &[Mutation::upsert(EntityKind::Task, id, 0, task("x"))],
        )
        .await
        .unwrap();
    laptop.pull(&store).await;

    let r = store
        .push(phone.author, &[Mutation::delete(EntityKind::Task, id, 1)])
        .await
        .unwrap();
    assert_eq!(r[0].status, MutationStatus::Applied);
    laptop.pull(&store).await;
    let tomb = &laptop.local[&id];
    assert!(tomb.deleted);
    assert!(tomb.data.is_none());
    assert!(store.list(user, EntityKind::Task).await.unwrap().is_empty());

    // Deleting again is a no-op, whatever version the device had.
    let again = store
        .push(laptop.author, &[Mutation::delete(EntityKind::Task, id, 1)])
        .await
        .unwrap();
    assert_eq!(again[0].status, MutationStatus::Applied);
    phone.pull(&store).await;
    assert_eq!(phone.version(id), 2);
}

#[tokio::test]
async fn retried_mutation_is_answered_from_cache() {
    let (store, user) = setup().await;
    let a = Author {
        user_id: user,
        device_id: None,
    };
    let id = new_id();
    let m = Mutation::upsert(EntityKind::Task, id, 0, task("once"));
    let first = store.push(a, std::slice::from_ref(&m)).await.unwrap();
    let rev_after_first = store.latest_rev(user).await.unwrap();
    let second = store.push(a, std::slice::from_ref(&m)).await.unwrap();
    assert_eq!(first, second);
    assert_eq!(store.latest_rev(user).await.unwrap(), rev_after_first);
}

#[tokio::test]
async fn invalid_data_is_rejected_and_rest_of_batch_applies() {
    let (store, user) = setup().await;
    let a = Author {
        user_id: user,
        device_id: None,
    };
    let good = new_id();
    let r = store
        .push(
            a,
            &[
                Mutation::upsert(EntityKind::Task, new_id(), 0, json!({ "title": "  " })),
                Mutation::upsert(EntityKind::Task, new_id(), 0, json!({ "title": 5 })),
                Mutation::upsert(EntityKind::Task, good, 0, task("fine")),
            ],
        )
        .await
        .unwrap();
    assert_eq!(r[0].status, MutationStatus::Rejected);
    assert!(r[0].error.as_deref().unwrap().starts_with("title"));
    assert_eq!(r[1].status, MutationStatus::Rejected);
    assert_eq!(r[2].status, MutationStatus::Applied);
    assert_eq!(store.list(user, EntityKind::Task).await.unwrap().len(), 1);
}

#[tokio::test]
async fn data_is_normalized_on_write() {
    let (store, user) = setup().await;
    let a = Author {
        user_id: user,
        device_id: None,
    };
    let id = new_id();
    let goal = new_id();
    store
        .push(
            a,
            &[Mutation::upsert(
                EntityKind::Task,
                id,
                0,
                json!({ "title": " x ", "goal_id": goal }),
            )],
        )
        .await
        .unwrap();
    let (_, t) = store.get_entity::<Task>(user, id).await.unwrap().unwrap();
    assert_eq!(t.title, "x");
    assert!(!t.is_inbox, "a task with a goal leaves the inbox");
}

#[tokio::test]
async fn kind_cannot_change_and_settings_use_the_user_id() {
    let (store, user) = setup().await;
    let a = Author {
        user_id: user,
        device_id: None,
    };
    let id = new_id();
    store
        .push(a, &[Mutation::upsert(EntityKind::Task, id, 0, task("x"))])
        .await
        .unwrap();
    let r = store
        .push(
            a,
            &[Mutation::upsert(
                EntityKind::Tag,
                id,
                1,
                json!({ "name": "t" }),
            )],
        )
        .await
        .unwrap();
    assert_eq!(r[0].status, MutationStatus::Rejected);

    let r = store
        .push(
            a,
            &[Mutation::upsert(
                EntityKind::Settings,
                new_id(),
                0,
                json!({}),
            )],
        )
        .await
        .unwrap();
    assert_eq!(r[0].status, MutationStatus::Rejected);
    let r = store
        .push(
            a,
            &[Mutation::upsert(
                EntityKind::Settings,
                user,
                0,
                json!({ "time_zone": "Europe/Kyiv" }),
            )],
        )
        .await
        .unwrap();
    assert_eq!(r[0].status, MutationStatus::Applied);
}

#[tokio::test]
async fn users_never_see_each_other() {
    let store = Store::in_memory().await.unwrap();
    let alice = store.create_user("a@x", "h", None, true).await.unwrap().id;
    let bob = store.create_user("b@x", "h", None, false).await.unwrap().id;
    let id = new_id();
    store
        .push(
            Author {
                user_id: alice,
                device_id: None,
            },
            &[Mutation::upsert(EntityKind::Task, id, 0, task("secret"))],
        )
        .await
        .unwrap();
    assert!(store.pull(bob, 0, 100).await.unwrap().records.is_empty());
    assert!(store.get(bob, id).await.unwrap().is_none());
    // Bob may even use the same id for his own record.
    let r = store
        .push(
            Author {
                user_id: bob,
                device_id: None,
            },
            &[Mutation::upsert(EntityKind::Task, id, 0, task("mine"))],
        )
        .await
        .unwrap();
    assert_eq!(r[0].status, MutationStatus::Applied);
    let (_, t) = store.get_entity::<Task>(alice, id).await.unwrap().unwrap();
    assert_eq!(t.title, "secret");
}

#[tokio::test]
async fn pull_pages_resume_without_gaps() {
    let (store, user) = setup().await;
    let a = Author {
        user_id: user,
        device_id: None,
    };
    let batch: Vec<_> = (0..7)
        .map(|i| Mutation::upsert(EntityKind::Task, new_id(), 0, task(&format!("t{i}"))))
        .collect();
    store.push(a, &batch).await.unwrap();

    let mut since = 0;
    let mut seen = Vec::new();
    loop {
        let page = store.pull(user, since, 3).await.unwrap();
        assert!(page.records.len() <= 3);
        seen.extend(page.records.iter().map(|r| r.rev));
        since = page.next_since;
        if !page.has_more {
            break;
        }
    }
    assert_eq!(seen.len(), 7);
    assert!(seen.windows(2).all(|w| w[0] < w[1]));
    // Nothing new: an empty page that keeps the cursor.
    let empty = store.pull(user, since, 3).await.unwrap();
    assert!(empty.records.is_empty());
    assert_eq!(empty.next_since, since);
}

#[tokio::test]
async fn backup_produces_a_readable_copy() {
    let dir = std::env::temp_dir().join(format!("kaizen-backup-{}", Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    let store = Store::open(dir.join("kaizen.db")).await.unwrap();
    let user = store.create_user("a@x", "h", None, true).await.unwrap().id;
    let id = new_id();
    store
        .push(
            Author {
                user_id: user,
                device_id: None,
            },
            &[Mutation::upsert(EntityKind::Task, id, 0, task("x"))],
        )
        .await
        .unwrap();
    let backup = dir.join("backup.db");
    store.backup_to(&backup).await.unwrap();
    store.close().await;

    let copy = Store::open(&backup).await.unwrap();
    assert!(copy.get_entity::<Task>(user, id).await.unwrap().is_some());
    copy.close().await;
    std::fs::remove_dir_all(dir).unwrap();
}
