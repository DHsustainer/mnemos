//! LanceDB integration for semantic search over Warm facts and Cold memories.
//!
//! Stores embeddings + payload in a single Lance dataset per collection.

use crate::error::Result;
use arrow_array::types::Float32Type;
use arrow_array::{
    FixedSizeListArray, Float32Array, RecordBatch, RecordBatchIterator, StringArray,
};
use arrow_schema::{DataType, Field, Schema};
use futures::TryStreamExt;
use lancedb::query::ExecutableQuery;
use lancedb::query::QueryBase;
use lancedb::{connect, Connection, Table};
use std::path::Path;
use std::sync::Arc;

#[derive(Clone)]
pub struct LanceStore {
    conn: Connection,
    dim: usize,
}

impl LanceStore {
    pub async fn open(path: impl AsRef<Path>, dim: usize) -> Result<Self> {
        let path_str = path.as_ref().to_string_lossy().to_string();
        let conn = connect(&path_str).execute().await?;
        Ok(Self { conn, dim })
    }

    pub async fn ensure_collection(&self, name: &str) -> Result<Table> {
        let names = self.conn.table_names().execute().await?;
        if names.iter().any(|n| n == name) {
            Ok(self.conn.open_table(name).execute().await?)
        } else {
            let schema = Arc::new(Schema::new(vec![
                Field::new("id", DataType::Utf8, false),
                Field::new("text", DataType::Utf8, false),
                Field::new("payload", DataType::Utf8, true),
                Field::new(
                    "vector",
                    DataType::FixedSizeList(
                        Arc::new(Field::new("item", DataType::Float32, true)),
                        self.dim as i32,
                    ),
                    false,
                ),
            ]));
            let empty = RecordBatchIterator::new(
                std::iter::empty::<arrow_array::RecordBatch>().map(Ok),
                schema.clone(),
            );
            // Workaround: use create_empty_table API
            let tbl = self
                .conn
                .create_table(name, Box::new(empty))
                .execute()
                .await?;
            Ok(tbl)
        }
    }

    pub async fn upsert(
        &self,
        collection: &str,
        items: Vec<(String, String, Option<String>, Vec<f32>)>,
    ) -> Result<()> {
        if items.is_empty() {
            return Ok(());
        }
        let table = self.ensure_collection(collection).await?;

        let ids = StringArray::from(items.iter().map(|i| i.0.clone()).collect::<Vec<_>>());
        let texts = StringArray::from(items.iter().map(|i| i.1.clone()).collect::<Vec<_>>());
        let payloads = StringArray::from(items.iter().map(|i| i.2.clone()).collect::<Vec<_>>());

        let vecs: Vec<Option<Vec<Option<f32>>>> = items
            .iter()
            .map(|i| Some(i.3.iter().map(|v| Some(*v)).collect()))
            .collect();
        let vec_array =
            FixedSizeListArray::from_iter_primitive::<Float32Type, _, _>(vecs, self.dim as i32);

        let schema = table.schema().await?;
        let batch = RecordBatch::try_new(
            schema.clone(),
            vec![
                Arc::new(ids),
                Arc::new(texts),
                Arc::new(payloads),
                Arc::new(vec_array),
            ],
        )?;
        let reader = RecordBatchIterator::new(vec![Ok(batch)].into_iter(), schema);
        table.add(Box::new(reader)).execute().await?;
        Ok(())
    }

    pub async fn search(
        &self,
        collection: &str,
        query_vec: Vec<f32>,
        k: usize,
    ) -> Result<Vec<SearchHit>> {
        let table = self.ensure_collection(collection).await?;
        let mut stream = table.vector_search(query_vec)?.limit(k).execute().await?;
        let mut hits = Vec::new();
        while let Some(batch) = stream.try_next().await? {
            let ids = batch
                .column_by_name("id")
                .and_then(|c| c.as_any().downcast_ref::<StringArray>())
                .ok_or_else(|| crate::error::Error::Other("missing id column".into()))?;
            let texts = batch
                .column_by_name("text")
                .and_then(|c| c.as_any().downcast_ref::<StringArray>())
                .ok_or_else(|| crate::error::Error::Other("missing text column".into()))?;
            let payloads = batch
                .column_by_name("payload")
                .and_then(|c| c.as_any().downcast_ref::<StringArray>());
            for i in 0..batch.num_rows() {
                hits.push(SearchHit {
                    id: ids.value(i).to_string(),
                    text: texts.value(i).to_string(),
                    payload: payloads.and_then(|p| {
                        if p.is_null(i) {
                            None
                        } else {
                            Some(p.value(i).to_string())
                        }
                    }),
                    score: 0.0,
                });
            }
        }
        Ok(hits)
    }
}

#[derive(Debug, Clone)]
pub struct SearchHit {
    pub id: String,
    pub text: String,
    pub payload: Option<String>,
    pub score: f32,
}
