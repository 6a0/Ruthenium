//! The options the server is told of (`Options.buildPlayerInformation`), sent again in
//! play when they are saved and differ from what it was told last
//! (`Options.broadcastOptions`, `ClientPacketListener.broadcastClientInformation`).

use ruthenium_protocol::packets::{ClientInformation, play};

use super::{Game, Phase};

impl Game {
    /// The options were saved: the first-person skin follows them, and in a level the
    /// server is told of them unless it was told the same last (the first time in play
    /// it is told even what it heard at login: `remoteClientInformation` starts empty).
    pub(super) fn options_information(&mut self, information: ClientInformation) {
        if self.phase == Phase::Play
            && self.world.is_some()
            && self.sent_information.as_ref() != Some(&information)
        {
            self.connection.send(play::client_information(&information));
            self.sent_information = Some(information.clone());
        }
        self.information = information;
    }
}
