-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- End-to-end encryption, part 6: meeting notes on the server, with the opt-in (docs/phase11.md
-- §6). The server can't read an encrypted workspace's recording or write its page, so the device
-- sends a readable copy of the recording (and the meeting's own notes, which the summary uses)
-- for this one job. The server transcribes and summarises, seals what it made to the person's
-- account key, and deletes the recording and the notes. Their device writes the result into the
-- page when it next looks, and then the server deletes that too.
ALTER TABLE meeting_jobs
    ADD COLUMN sealed boolean NOT NULL DEFAULT false,
    -- The readable recording, in storage, while the job runs.
    ADD COLUMN readable text,
    ADD COLUMN notes text,
    ADD COLUMN instructions text,
    -- Where it's up to, for the device to show (the server can't write the Status column).
    ADD COLUMN progress text,
    -- What it made, sealed to the account key of this version, until the device takes it.
    ADD COLUMN result_version integer,
    ADD COLUMN result_key bytea,
    ADD COLUMN result bytea,
    ADD COLUMN taken boolean NOT NULL DEFAULT false;
