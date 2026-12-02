//! Asking the permission broker for a change that needs an administrator
//! (MIKSPEC-0108.R13).

use mikros_rt::exec::Reactor;
use mikros_rt::interfaces::__midl::endpoints;
use mikros_rt::interfaces::mikros::permissions::{Broker, BrokerAsyncClient, Decision};
use mikros_rt::interfaces::mikros::service::{ClientIdentity, DirectoryAsyncClient};
use std::cell::RefCell;
use std::rc::Rc;

const BROKER: &str = "mikros.permissions.Broker";

/// The permission that each protected change asks for, once for each call.
pub const WRITE: &str = "admin.settings.write";

/// What the broker said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Allowed,
    Denied,
    /// The broker could not be reached.
    Unreachable,
}

pub struct Asker {
    directory: DirectoryAsyncClient,
    reactor: Reactor,
    client: RefCell<Option<Rc<BrokerAsyncClient>>>,
}

impl Asker {
    pub fn new(directory: DirectoryAsyncClient, reactor: Reactor) -> Asker {
        Asker {
            directory,
            reactor,
            client: RefCell::new(None),
        }
    }

    /// The connection to the broker, made when it is first needed and
    /// again after it failed.
    async fn connection(&self) -> Option<Rc<BrokerAsyncClient>> {
        if let Some(client) = self.client.borrow().clone() {
            return Some(client);
        }

        let (client, server) = endpoints::<Broker>().ok()?;
        let connected = self
            .directory
            .connect(BROKER.into(), None, server.into_handle())
            .await;
        if !matches!(connected, Ok(Ok(_))) {
            return None;
        }

        let client = Rc::new(BrokerAsyncClient::new(client, self.reactor.clone()));
        *self.client.borrow_mut() = Some(client.clone());
        Some(client)
    }

    /// Asks with `Request`, never `Check`, for `permission` for the process
    /// of `client`, with `reason`: the broker asks an administrator each
    /// time and the answer is for this call only.
    pub async fn request(
        &self,
        client: &ClientIdentity,
        permission: &str,
        reason: String,
    ) -> Answer {
        let Some(broker) = self.connection().await else {
            return Answer::Unreachable;
        };

        match broker
            .request(client.clone(), permission.into(), reason)
            .await
        {
            Ok(Ok(r)) if r.decision == Decision::Allowed => Answer::Allowed,
            Ok(Ok(_)) => Answer::Denied,
            Ok(Err(_)) => Answer::Denied,
            Err(_) => {
                // The channel failed: connect again next time.
                *self.client.borrow_mut() = None;
                Answer::Unreachable
            }
        }
    }
}
