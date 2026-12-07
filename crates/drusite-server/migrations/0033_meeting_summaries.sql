-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Meetings, 1.6.4: transcribing a recording and summarising a meeting are separate jobs. A
-- recording is transcribed when it's made; the summary is written when the person asks for it,
-- from the meeting's transcript and notes. Apps before 1.6.4 still ask for both at once.
ALTER TABLE meeting_jobs
    ADD COLUMN kind text NOT NULL DEFAULT 'transcribe'
        CHECK (kind IN ('transcribe', 'summarize')),
    -- A transcribe job summarises after (what apps before 1.6.4 asked for).
    ADD COLUMN then_summarize boolean NOT NULL DEFAULT true,
    -- A summarize job in an end-to-end encrypted workspace: the transcript the device sent,
    -- deleted with its notes when the job ends.
    ADD COLUMN transcript text;
