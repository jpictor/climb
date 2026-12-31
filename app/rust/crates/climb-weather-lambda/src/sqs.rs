//! SQS record helpers shared by the two functions (batch size 1, partial batch responses).

use aws_lambda_events::event::sqs::{BatchItemFailure, SqsBatchResponse, SqsMessage};

/// What to tell SQS about one record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Disposition {
    /// Delete the message (done, or rejected for good).
    Done,
    /// Report a batch-item failure, so SQS delivers the message again after its visibility
    /// timeout (and to the dead-letter queue after maxReceiveCount).
    Retry,
}

pub fn receive_count(record: &SqsMessage) -> u32 {
    record
        .attributes
        .get("ApproximateReceiveCount")
        .and_then(|value| value.parse().ok())
        .unwrap_or(1)
}

pub fn response(retry: Vec<String>) -> SqsBatchResponse {
    let mut response = SqsBatchResponse::default();
    response.batch_item_failures = retry
        .into_iter()
        .map(|identifier| {
            let mut failure = BatchItemFailure::default();
            failure.item_identifier = identifier;
            failure
        })
        .collect();
    response
}
