//! The legacy Rules Library: an LMDB database, read through heed, that
//! `rules_to_skills_migration` opens once to move its rules to Skills and
//! AGENTS.md.

use anyhow::Result;
use chrono::{DateTime, Utc};
use collections::HashMap;
use gpui::{AppContext, SharedString, Task};
use heed::{
    Database, RoTxn,
    types::{SerdeBincode, SerdeJson, Str},
};
use serde::{Deserialize, Serialize};
use std::path::Path;
use strum::IntoEnumIterator as _;
use text::LineEnding;
use util::ResultExt;
use uuid::Uuid;

use crate::{BuiltInPrompt, PromptId, PromptMetadata, UserPromptId};

impl PromptMetadata {
    fn builtin(builtin: BuiltInPrompt) -> Self {
        Self {
            id: PromptId::BuiltIn(builtin),
            title: Some(builtin.title().into()),
            default: false,
            saved_at: DateTime::default(),
        }
    }
}

pub(crate) struct PromptStore {
    env: heed::Env,
    metadata_cache: MetadataCache,
    bodies: Database<SerdeJson<PromptId>, Str>,
}

#[derive(Default)]
struct MetadataCache {
    metadata: Vec<PromptMetadata>,
    metadata_by_id: HashMap<PromptId, PromptMetadata>,
}

impl MetadataCache {
    fn from_db(
        db: Database<SerdeJson<PromptId>, SerdeJson<PromptMetadata>>,
        txn: &RoTxn,
    ) -> Result<Self> {
        let mut cache = MetadataCache::default();
        for result in db.iter(txn)? {
            // Fail-open: skip records that can't be decoded (e.g. from a different branch)
            // rather than failing the entire prompt store initialization.
            let Ok((prompt_id, metadata)) = result else {
                log::warn!(
                    "Skipping unreadable prompt record in database: {:?}",
                    result.err()
                );
                continue;
            };
            cache.metadata.push(metadata.clone());
            cache.metadata_by_id.insert(prompt_id, metadata);
        }

        // Insert all the built-in prompts that were not customized by the user
        for builtin in BuiltInPrompt::iter() {
            let builtin_id = PromptId::BuiltIn(builtin);
            if !cache.metadata_by_id.contains_key(&builtin_id) {
                let metadata = PromptMetadata::builtin(builtin);
                cache.metadata.push(metadata.clone());
                cache.metadata_by_id.insert(builtin_id, metadata);
            }
        }
        cache.sort();
        Ok(cache)
    }

    fn sort(&mut self) {
        self.metadata.sort_unstable_by(|a, b| {
            a.title
                .cmp(&b.title)
                .then_with(|| b.saved_at.cmp(&a.saved_at))
        });
    }
}

impl PromptStore {
    pub(crate) fn open(db_path: &Path) -> Result<Option<Self>> {
        if !db_path.join("data.mdb").try_exists()? {
            return Ok(None);
        }

        let db_env = unsafe {
            heed::EnvOpenOptions::new()
                .map_size(1024 * 1024 * 1024) // 1GB
                .max_dbs(4) // Metadata and bodies (possibly v1 of both as well)
                .open(db_path)?
        };

        let mut txn = db_env.write_txn()?;
        let metadata = db_env.create_database(&mut txn, Some("metadata.v2"))?;
        let bodies = db_env.create_database(&mut txn, Some("bodies.v2"))?;
        txn.commit()?;

        Self::upgrade_dbs(&db_env, metadata, bodies).log_err();

        let txn = db_env.read_txn()?;
        let metadata_cache = MetadataCache::from_db(metadata, &txn)?;
        txn.commit()?;

        Ok(Some(Self {
            env: db_env,
            metadata_cache,
            bodies,
        }))
    }

    fn upgrade_dbs(
        env: &heed::Env,
        metadata_db: heed::Database<SerdeJson<PromptId>, SerdeJson<PromptMetadata>>,
        bodies_db: heed::Database<SerdeJson<PromptId>, Str>,
    ) -> Result<()> {
        let mut txn = env.write_txn()?;
        let Some(bodies_v1_db) = env
            .open_database::<SerdeBincode<PromptIdV1>, SerdeBincode<String>>(
                &txn,
                Some("bodies"),
            )?
        else {
            return Ok(());
        };
        let mut bodies_v1 = bodies_v1_db
            .iter(&txn)?
            .collect::<heed::Result<HashMap<_, _>>>()?;

        let Some(metadata_v1_db) = env
            .open_database::<SerdeBincode<PromptIdV1>, SerdeBincode<PromptMetadataV1>>(
                &txn,
                Some("metadata"),
            )?
        else {
            return Ok(());
        };
        let metadata_v1 = metadata_v1_db
            .iter(&txn)?
            .collect::<heed::Result<HashMap<_, _>>>()?;

        for (prompt_id_v1, metadata_v1) in metadata_v1 {
            let prompt_id_v2 = UserPromptId(prompt_id_v1.0).into();
            let Some(body_v1) = bodies_v1.remove(&prompt_id_v1) else {
                continue;
            };

            if metadata_db
                .get(&txn, &prompt_id_v2)?
                .is_none_or(|metadata_v2| metadata_v1.saved_at > metadata_v2.saved_at)
            {
                metadata_db.put(
                    &mut txn,
                    &prompt_id_v2,
                    &PromptMetadata {
                        id: prompt_id_v2,
                        title: metadata_v1.title.clone(),
                        default: metadata_v1.default,
                        saved_at: metadata_v1.saved_at,
                    },
                )?;
                bodies_db.put(&mut txn, &prompt_id_v2, &body_v1)?;
            }
        }

        txn.commit()?;

        Ok(())
    }

    pub(crate) fn load(&self, id: PromptId, cx: &impl AppContext) -> Task<Result<String>> {
        let env = self.env.clone();
        let bodies = self.bodies;
        cx.background_spawn(async move {
            let txn = env.read_txn()?;
            let mut prompt: String = match bodies.get(&txn, &id)? {
                Some(body) => body.into(),
                None => {
                    if let Some(built_in) = id.as_built_in() {
                        built_in.default_content().into()
                    } else {
                        anyhow::bail!("prompt not found")
                    }
                }
            };
            LineEnding::normalize(&mut prompt);
            Ok(prompt)
        })
    }

    pub(crate) fn all_prompt_metadata(&self) -> &[PromptMetadata] {
        &self.metadata_cache.metadata
    }
}

/// Deprecated: Legacy V1 prompt ID format, used only for migrating data from old databases. Use `PromptId` instead.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Hash)]
pub(crate) struct PromptIdV1(pub(crate) Uuid);

impl From<UserPromptId> for PromptIdV1 {
    fn from(id: UserPromptId) -> Self {
        PromptIdV1(id.0)
    }
}

/// Deprecated: Legacy V1 prompt metadata format, used only for migrating data from old databases. Use `PromptMetadata` instead.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct PromptMetadataV1 {
    pub(crate) id: PromptIdV1,
    pub(crate) title: Option<SharedString>,
    pub(crate) default: bool,
    pub(crate) saved_at: DateTime<Utc>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[test]
    fn opening_a_missing_library_does_not_create_it() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let missing = temp_dir.path().join("prompts-library-db.0.mdb");
        assert!(PromptStore::open(&missing)?.is_none());
        assert!(!missing.try_exists()?);
        assert!(PromptStore::open(temp_dir.path())?.is_none());
        assert!(!temp_dir.path().join("data.mdb").try_exists()?);
        Ok(())
    }

    #[gpui::test]
    async fn test_built_in_prompt_load(cx: &mut TestAppContext) {
        cx.executor().allow_parking();

        let temp_dir = tempfile::tempdir().unwrap();
        let db_path = temp_dir.path();
        let env = unsafe { heed::EnvOpenOptions::new().open(db_path) }.unwrap();
        env.prepare_for_closing().wait();
        let store = PromptStore::open(db_path).unwrap().unwrap();

        let commit_message_id = PromptId::BuiltIn(BuiltInPrompt::CommitMessage);

        let loaded_content = store.load(commit_message_id, cx).await.unwrap();

        let mut expected_content = BuiltInPrompt::CommitMessage.default_content().to_string();
        LineEnding::normalize(&mut expected_content);
        assert_eq!(
            loaded_content.trim(),
            expected_content.trim(),
            "Loading a built-in prompt not in DB should return default content"
        );

        assert!(
            store
                .all_prompt_metadata()
                .iter()
                .any(|metadata| metadata.id == commit_message_id),
            "Built-in prompt should always be in cache"
        );
    }
}
