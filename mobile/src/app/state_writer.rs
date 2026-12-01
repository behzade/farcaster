use std::{io, sync::mpsc};

type ResultSender = async_channel::Sender<Result<(), String>>;

enum Update<T> {
    Save(T, ResultSender),
    Flush(ResultSender),
}

/// One writer per state file. A receipt completes after that snapshot reaches disk.
pub(super) struct StateWriter<T>(mpsc::Sender<Update<T>>);

pub(super) struct Receipt(async_channel::Receiver<Result<(), String>>);

impl Receipt {
    pub(super) async fn wait(self) -> Result<(), String> {
        self.0
            .recv()
            .await
            .map_err(|_| "Mobile state writer stopped".to_owned())?
    }
}

impl<T: Send + 'static> StateWriter<T> {
    pub(super) fn new(mut persist: impl FnMut(&T) -> io::Result<()> + Send + 'static) -> Self {
        let (send, receive) = mpsc::channel();
        if let Err(error) = std::thread::Builder::new()
            .name("mobile-state".into())
            .spawn(move || {
                let mut pending = None;
                for update in receive {
                    let reply = match update {
                        Update::Save(value, reply) => {
                            pending = Some(value);
                            reply
                        }
                        Update::Flush(reply) => reply,
                    };
                    let result = pending.as_ref().map_or(Ok(()), &mut persist);
                    match &result {
                        Ok(()) => pending = None,
                        Err(error) => log::warn!("Could not save mobile state: {error}"),
                    }
                    let _ = reply.try_send(result.map_err(|e| e.to_string()));
                }
            })
        {
            log::error!("Could not start mobile state writer: {error}");
        }
        Self(send)
    }

    fn enqueue(&self, update: impl FnOnce(ResultSender) -> Update<T>) -> Receipt {
        let (reply, result) = async_channel::bounded(1);
        if self.0.send(update(reply)).is_err() {
            log::error!("Mobile state writer stopped");
        }
        Receipt(result)
    }

    pub(super) fn save(&self, snapshot: T) -> Receipt {
        self.enqueue(|reply| Update::Save(snapshot, reply))
    }

    pub(super) fn flush(&self) -> Receipt {
        self.enqueue(Update::Flush)
    }
}

#[cfg(test)]
#[path = "state_writer_tests.rs"]
mod tests;
