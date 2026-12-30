+++
id = "chrysopoet/belljar/dpam"
area = "interfaces"
needs = ["chrysopoet/belljar/zyq4", "chrysopoet/belljar/rncn", "chrysopoet/belljar/as6z", "chrysopoet/belljar/2qux", "chrysopoet/belljar/srkc", "chrysopoet/belljar/x397"]

[[claim]]
id = "c1"
text = "Duplicates share the file offset and status flags, and a closed name leaves the others open"
check = "test crates/belljar-linux/tests/pipes.rs::duplicates_share_the_offset_and_the_status_flags"

[[claim]]
id = "c2"
text = "A layer file and a device can be duplicated"
check = "test crates/belljar-linux/tests/pipes.rs::a_layer_file_and_a_device_are_duplicated_too"

[[claim]]
id = "c3"
text = "dup3 answers its errors in Linux's order"
check = "test crates/belljar-linux/tests/pipes.rs::dup3_follows_linux"

[[claim]]
id = "c4"
text = "The standard streams close like any descriptor, the lowest free number is taken, and a write to a duplicate of a standard stream goes to the host as that stream's write"
check = "test crates/belljar-linux/tests/pipes.rs::the_standard_streams_close_and_take_another_file"

[[claim]]
id = "c5"
text = "A pipe carries bytes in order, its read end is a FIFO and not seekable, and a write with no reader is EPIPE"
check = "test crates/belljar-linux/tests/pipes.rs::a_pipe_carries_bytes_and_ends_as_linux_says"

[[claim]]
id = "c6"
text = "pipe2 accepts only its flags, and a pipe past the world's table is ENFILE"
check = "test crates/belljar-linux/tests/pipes.rs::pipe2_checks_its_flags_and_its_limits"

[[claim]]
id = "c7"
text = "An empty read waits, and a write wakes the waiter"
check = "test crates/belljar-linux/tests/pipes.rs::a_read_of_an_empty_pipe_waits_for_a_write"

[[claim]]
id = "c8"
text = "A blocking write waits for room and answers the whole count, in order"
check = "test crates/belljar-linux/tests/pipes.rs::a_blocking_write_waits_for_room_and_answers_every_byte"

[[claim]]
id = "c9"
text = "A small write is whole or waits"
check = "test crates/belljar-linux/tests/pipes.rs::a_small_write_is_whole_or_waits"

[[claim]]
id = "c10"
text = "A gathered write reaches a pipe in order"
check = "test crates/belljar-linux/tests/pipes.rs::a_gathered_write_reaches_a_pipe_in_order"

[[claim]]
id = "c11"
text = "ppoll reports a pipe's ends as they are"
check = "test crates/belljar-linux/tests/pipes.rs::poll_reports_a_pipe_as_it_is"

[[claim]]
id = "c12"
text = "Two threads pass bytes through a pipe, each waiting for the other"
check = "test crates/belljar-hvf/tests/pipes.rs::bytes_cross_a_pipe_between_two_threads_that_wait_for_each_other"

[[claim]]
id = "c13"
text = "A pipe takes the standard output and gives it back"
check = "test crates/belljar-hvf/tests/pipes.rs::a_pipe_in_one_thread_and_standard_output_pointed_at_it"

[[claim]]
id = "c14"
text = "A socket pair carries bytes both ways, as two pipes, for stream and seqpacket types"
check = "test crates/belljar-linux/tests/pipes.rs::a_socket_pair_carries_bytes_both_ways_as_two_pipes"

[[claim]]
id = "c15"
text = "socketpair checks its arguments and a sealed world without a port refuses socket"
check = "test crates/belljar-linux/tests/pipes.rs::socketpair_checks_its_arguments_and_gives_its_flags"

[[claim]]
id = "c16"
text = "A receive waits for the peer and ends with 0 when the peer closes"
check = "test crates/belljar-linux/tests/pipes.rs::a_receive_waits_for_the_peer_and_ends_when_the_peer_closes"

[[claim]]
id = "c17"
text = "A send to a closed peer is EPIPE and raises SIGPIPE unless MSG_NOSIGNAL is given"
check = "test crates/belljar-linux/tests/pipes.rs::a_send_to_a_closed_peer_is_epipe_and_raises_sigpipe_unless_asked_not_to"

[[claim]]
id = "c18"
text = "Flags a socket does not carry are refused, and socket calls on what is not a socket are ENOTSOCK"
check = "test crates/belljar-linux/tests/pipes.rs::a_socket_refuses_what_it_does_not_carry_and_what_is_not_a_socket"

[[claim]]
id = "c19"
text = "A socketpair end has a socket stat, no name, and is not seekable"
check = "test crates/belljar-linux/tests/pipes.rs::a_socket_has_a_socket_stat_no_name_and_is_not_seekable"

[[claim]]
id = "c20"
text = "A socket is readable with bytes or once its peer is gone, and a poll waits for it"
check = "test crates/belljar-linux/tests/pipes.rs::poll_reports_a_socket_as_it_is"

[[claim]]
id = "c21"
text = "A duplicate keeps a pair open until its last name closes"
check = "test crates/belljar-linux/tests/pipes.rs::a_poll_waits_for_a_socket_and_a_duplicate_keeps_the_pair_open"

[[claim]]
id = "c22"
text = "A pair uses two pipes and gives them back when closed"
check = "test crates/belljar-linux/tests/pipes.rs::socket_pairs_use_two_pipes_each_and_give_them_back"

[[claim]]
id = "c23"
text = "A socket pair ends when the child execs and carries what it sent"
check = "test crates/belljar-hvf/tests/fork.rs::a_socket_pair_ends_when_the_child_execs_and_carries_what_it_sent"

[[claim]]
id = "c24"
text = "Round trips over a socket pair complete"
check = "test crates/belljar-hvf/tests/pipes.rs::round_trips_over_a_socket_pair_complete"

[[claim]]
id = "c25"
text = "A world holds files open until its descriptor table is full, the next open is refused as too many open files, and closing one makes room for exactly one"
check = "test crates/belljar-linux/tests/limits.rs::a_world_holds_fds_files_open_and_the_next_open_is_emfile"

[[claim]]
id = "c26"
text = "Each descriptor's close-on-exec mark is kept and read back for every descriptor of the table, and a descriptor past the table is a bad descriptor"
check = "test crates/belljar-linux/tests/limits.rs::the_close_on_exec_mark_is_kept_for_every_descriptor"

[[claim]]
id = "c27"
text = "A child and its parent share the world's open descriptions, so a child's opens stop when the world's count of them is full"
check = "test crates/belljar-linux/tests/limits.rs::the_worlds_descriptions_are_shared_by_its_processes_past_256"

[[claim]]
id = "c28"
text = "Pipes in every block of their buffers keep the bytes written to each, read back whole"
check = "test crates/belljar-hvf/tests/pipes.rs::pipes_in_every_block_of_their_buffers_keep_their_bytes"

[[claim]]
id = "c29"
text = "A world holds 1,024 descriptors, and the open past the last is refused with EMFILE"
check = "test crates/belljar-linux/tests/limits.rs::a_world_holds_fds_files_open_and_the_next_open_is_emfile"

[[claim]]
id = "c30"
text = "Descriptions of a world are shared by its processes past 256 and run out together at the world's limit"
check = "test crates/belljar-linux/tests/limits.rs::the_worlds_descriptions_are_shared_by_its_processes_past_256"

[[claim]]
id = "c31"
text = "A process's end frees only the descriptions it named, and its parent's descriptions stay open"
check = "test crates/belljar-linux/tests/limits.rs::the_worlds_descriptions_are_shared_by_its_processes_past_256"

[[claim]]
id = "c32"
text = "A table of zeroes holds only free entries, so each new world starts with only the standard streams open"
check = "test crates/belljar-linux/tests/limits.rs::a_table_of_zeroes_is_a_table_of_free_entries_for_one_sentry_after_another"

[[claim]]
id = "c33"
text = "The close-on-exec mark given at each open is kept for every descriptor the world holds"
check = "test crates/belljar-linux/tests/limits.rs::the_close_on_exec_mark_is_kept_for_every_descriptor"

[[claim]]
id = "c34"
text = "A world holds 511 pipes at once, and the pipe past them is refused with ENFILE"
check = "test crates/belljar-linux/tests/pipes.rs::pipe2_checks_its_flags_and_its_limits"

[[claim]]
id = "c35"
text = "Waiters on the highest pipes and on the poll word are woken in order"
check = "test crates/belljar-linux/tests/pipes.rs::waiters_on_the_last_pipes_and_on_the_poll_word_are_woken_in_order"

[[claim]]
id = "c36"
text = "A socket pair takes two pipes, so 255 pairs fit, and closing a pair gives both pipes back"
check = "test crates/belljar-linux/tests/pipes.rs::socket_pairs_use_two_pipes_each_and_give_them_back"

[[claim]]
id = "c37"
text = "Pipes in each block of their buffers keep the bytes written to them"
check = "test crates/belljar-hvf/tests/pipes.rs::pipes_in_every_block_of_their_buffers_keep_their_bytes"

[[claim]]
id = "c38"
text = "The sentry's wait words lie in its own block below the tables and outside the program's memory"
check = "test crates/belljar-hvf/src/layout.rs::the_wait_words_lie_in_free_words_of_the_sentrys_block"

[[claim]]
id = "c39"
text = "A poll with nothing ready waits for a change of a pipe, and a write wakes it"
check = "test crates/belljar-linux/tests/pipes.rs::a_poll_with_nothing_ready_waits_for_a_change_of_a_pipe"

[[claim]]
id = "c40"
text = "A poll is woken by the close of the writer and reports the hang-up"
check = "test crates/belljar-linux/tests/pipes.rs::a_poll_is_woken_by_the_close_of_the_writer"

[[claim]]
id = "c41"
text = "A poll with a limit gives up at its time and keeps the time across wakes"
check = "test crates/belljar-linux/tests/pipes.rs::a_poll_gives_up_at_its_time_and_keeps_it_across_wakes"

[[claim]]
id = "c42"
text = "A poll that finds something ready forgets its time"
check = "test crates/belljar-linux/tests/pipes.rs::a_poll_that_finds_something_ready_forgets_its_time"

[[claim]]
id = "c43"
text = "A poll of no descriptors waits for its time or for none"
check = "test crates/belljar-linux/tests/threads.rs::ppoll_finds_every_descriptor_ready_and_waits_only_when_asked_for_nothing"

[[claim]]
id = "c44"
text = "A poll waits for a write and for a close, and gives up on time"
check = "test crates/belljar-hvf/tests/pipes.rs::a_poll_waits_for_a_write_and_for_a_close_and_gives_up_on_time"

[[claim]]
id = "c45"
text = "Round trips that wait in poll complete"
check = "test crates/belljar-hvf/tests/pipes.rs::round_trips_that_wait_in_poll_complete"

[[claim]]
id = "c46"
text = "pselect6 refuses a negative count, a time of a billion nanoseconds or more, and sets or times the program cannot read, and a named descriptor that is not open is EBADF"
check = "test crates/belljar-linux/tests/pipes.rs::a_select_refuses_what_linux_refuses"

[[claim]]
id = "c47"
text = "pselect6 reports each set as poll does, writes back only the ready descriptors, and reports no descriptor as an exception"
check = "test crates/belljar-linux/tests/pipes.rs::a_select_reports_each_set_as_poll_does_and_writes_it_back"

[[claim]]
id = "c48"
text = "A pselect6 with nothing ready keeps its sets while it waits and writes back the time left when a byte arrives"
check = "test crates/belljar-linux/tests/pipes.rs::a_select_waits_keeps_its_sets_and_gives_back_the_time_left"

[[claim]]
id = "c49"
text = "A poll writes back the time left when it returns, as pselect6 does"
check = "test crates/belljar-linux/tests/pipes.rs::a_poll_gives_back_the_time_left_too"

[[claim]]
id = "c50"
text = "A poll cut short by a signal ends with EINTR and forgets its time"
check = "test crates/belljar-linux/tests/signals.rs::a_poll_cut_short_by_a_signal_is_eintr_and_forgets_its_time"

[[claim]]
id = "c51"
text = "A pselect6 whose signal-mask pair has a size other than 8 is refused with EINVAL"
check = "test crates/belljar-linux/tests/signals.rs::a_wait_mask_is_checked_and_given_back_when_the_call_returns_with_no_signal"

[[claim]]
id = "c52"
text = "A pselect6 on a pipe waits for a writer and returns with its set and time as Linux gives them"
check = "test crates/belljar-hvf/tests/pipes.rs::a_select_waits_with_its_mask_and_gives_its_sets_and_time_back"

[[claim]]
id = "c53"
text = "A counter adds what is written to it and gives its count on read, a semaphore counter gives one at a time, and a write of all ones is refused"
check = "test crates/belljar-linux/tests/events.rs::a_counter_adds_on_write_and_gives_its_count_on_read"

[[claim]]
id = "c54"
text = "A counter refuses unsupported flags and answers fstat, lseek, mmap and ioctl as an event counter does, and at most 32 counters are open"
check = "test crates/belljar-linux/tests/events.rs::a_counter_checks_its_flags_and_answers_as_a_file_with_no_name"

[[claim]]
id = "c55"
text = "A read of an empty counter waits for a write from another thread"
check = "test crates/belljar-linux/tests/events.rs::a_blocking_read_of_an_empty_counter_waits_for_a_write"

[[claim]]
id = "c56"
text = "epoll_ctl refuses an unknown descriptor, a set in a set, a file and a set's own descriptor with Linux's errors"
check = "test crates/belljar-linux/tests/events.rs::epoll_ctl_follows_linux"

[[claim]]
id = "c57"
text = "A level-triggered entry is reported while ready, and a wait with nothing ready blocks until a write"
check = "test crates/belljar-linux/tests/events.rs::a_level_triggered_entry_is_reported_while_ready_and_a_wait_blocks_until_a_change"

[[claim]]
id = "c58"
text = "A wait with a time limit gives up at that time"
check = "test crates/belljar-linux/tests/events.rs::a_wait_with_a_limit_gives_up_at_its_time"

[[claim]]
id = "c59"
text = "An edge-triggered entry reports each change once"
check = "test crates/belljar-linux/tests/events.rs::an_edge_triggered_entry_reports_each_change_once"

[[claim]]
id = "c60"
text = "A one-shot entry reports once until it is changed again"
check = "test crates/belljar-linux/tests/events.rs::a_one_shot_entry_reports_once_until_it_is_changed"

[[claim]]
id = "c61"
text = "A wait reports no more events than it was asked for"
check = "test crates/belljar-linux/tests/events.rs::a_wait_reports_at_most_max_events"

[[claim]]
id = "c62"
text = "A description that closes leaves every set, a duplicate keeps the entry, and at most 32 sets exist"
check = "test crates/belljar-linux/tests/events.rs::a_closed_description_leaves_every_set_and_a_closed_set_is_free_again"

[[claim]]
id = "c63"
text = "ppoll reports a counter and a set as ready"
check = "test crates/belljar-linux/tests/events.rs::ppoll_reports_a_counter_and_a_set"

[[claim]]
id = "c64"
text = "An entry of a socket reports the peer's close when it is asked for"
check = "test crates/belljar-linux/tests/events.rs::an_entry_of_a_socket_reports_the_peers_close_as_asked"

[[claim]]
id = "c65"
text = "capget reports no capability to the program"
check = "test crates/belljar-linux/tests/events.rs::capget_reports_no_capability"

[[claim]]
id = "c66"
text = "io_uring calls are refused, so a program falls back to epoll"
check = "test crates/belljar-linux/tests/events.rs::io_uring_is_not_there_so_a_program_falls_back"

[[claim]]
id = "c67"
text = "getsockopt answers a socket pair's buffer sizes and a zero error"
check = "test crates/belljar-linux/tests/events.rs::getsockopt_gives_a_pairs_buffers_and_no_error"

[[claim]]
id = "c68"
text = "shutdown ends one side of a socket pair, and the close of the pair frees what is left"
check = "test crates/belljar-linux/tests/events.rs::shutdown_ends_a_side_of_a_pair_and_its_close_frees_the_rest"

[[claim]]
id = "c69"
text = "shutdown of a descriptor that is not a socket is ENOTSOCK"
check = "test crates/belljar-linux/tests/events.rs::shutdown_of_what_is_not_a_socket_is_enotsock"

[[claim]]
id = "c70"
text = "Code written at run time runs after the program reads the cache type register and cleans and invalidates caches by address"
check = "test crates/belljar-hvf/tests/events.rs::code_written_at_run_time_runs_after_the_cache_instructions_a_jit_uses"

[[claim]]
id = "c71"
text = "An epoll wait ends when another thread adds to a counter, and the edge is reported once"
check = "test crates/belljar-hvf/tests/events.rs::an_epoll_wait_ends_when_another_thread_adds_to_a_counter_and_an_edge_is_reported_once"

[[claim]]
id = "c72"
text = "Round trips between two threads that wait in epoll complete"
check = "test crates/belljar-hvf/tests/events.rs::round_trips_that_wait_in_epoll_complete"

[[claim]]
id = "c73"
text = "An inotify instance takes only the flags Linux accepts, and a world holds a limited number of instances, the next being refused with EMFILE"
check = "test crates/belljar-linux/tests/inotify.rs::an_instance_takes_its_flags_and_has_a_limit"

[[claim]]
id = "c74"
text = "Without a watch area an instance is refused with ENOMEM, and a world with no layer watches the image's files"
check = "test crates/belljar-linux/tests/inotify.rs::a_memory_with_no_area_refuses_an_instance_and_a_world_with_no_layer_watches_the_image"

[[claim]]
id = "c75"
text = "Adding a watch refuses a mask with no event bit and a missing path, and a folder-only watch of a file is refused with ENOTDIR"
check = "test crates/belljar-linux/tests/inotify.rs::adding_a_watch_checks_its_mask_and_its_path"

[[claim]]
id = "c76"
text = "Watching the same entry again, through a symlink too, gives the same watch number"
check = "test crates/belljar-linux/tests/inotify.rs::adding_a_watch_checks_its_mask_and_its_path"

[[claim]]
id = "c77"
text = "A watched file reports its own writes, mode change and close, and its removal ends the watch"
check = "test crates/belljar-linux/tests/inotify.rs::a_watched_file_sees_its_own_changes_and_its_removal_ends_the_watch"

[[claim]]
id = "c78"
text = "A rename gives its two folder events a shared link, and a watch on the entry follows it"
check = "test crates/belljar-linux/tests/inotify.rs::a_rename_ties_its_two_events_and_a_watch_follows_the_entry"

[[claim]]
id = "c79"
text = "A file made, written twice and closed in a watched folder reports a create, one merged modify and a close-write"
check = "test crates/belljar-linux/tests/inotify.rs::a_file_made_written_and_closed_in_a_watched_folder"

[[claim]]
id = "c80"
text = "A full queue ends with a single overflow event"
check = "test crates/belljar-linux/tests/inotify.rs::a_full_queue_ends_with_one_overflow"

[[claim]]
id = "c81"
text = "Removing a watch reports it ignored, and a one-shot watch ends after its first event"
check = "test crates/belljar-linux/tests/inotify.rs::removing_a_watch_says_ignored_and_a_oneshot_ends_after_its_event"

[[claim]]
id = "c82"
text = "A world takes 8,192 watches and refuses the next with ENOSPC"
check = "test crates/belljar-linux/tests/inotify.rs::a_world_has_8192_watches"

[[claim]]
id = "c83"
text = "A closed instance leaves no watch behind for a later instance"
check = "test crates/belljar-linux/tests/inotify.rs::a_closed_instance_leaves_no_watch"

[[claim]]
id = "c84"
text = "An epoll reports an instance readable while it holds an event"
check = "test crates/belljar-linux/tests/inotify.rs::epoll_sees_an_instance_readable_once_it_holds_an_event"

[[claim]]
id = "c85"
text = "A read of an instance without non-block waits while it holds no event"
check = "test crates/belljar-linux/tests/inotify.rs::a_read_takes_whole_events_and_a_blocking_read_waits"

[[claim]]
id = "c86"
text = "A folder made and removed is reported as a folder"
check = "test crates/belljar-linux/tests/inotify.rs::a_folder_made_and_removed_says_it_is_a_folder"

[[claim]]
id = "c87"
text = "Random changes under random watches give whole, valid events"
check = "test crates/belljar-linux/tests/inotify.rs::random_changes_under_random_watches_give_whole_valid_events"

[[claim]]
id = "c88"
text = "A blocking read ends with another thread's changes, in order"
check = "test crates/belljar-hvf/tests/inotify.rs::a_blocking_read_ends_with_another_threads_changes_in_order"

[[claim]]
id = "c89"
text = "/proc/stat has a summed cpu line, a line for each processor, and the boot time and process count"
check = "test crates/belljar-linux/src/procfs.rs::proc_stat_has_a_line_for_each_processor_in_linuxs_format"

[[claim]]
id = "c90"
text = "/proc/cpuinfo has one block for each processor, and the first block reports BogoMIPS 48.00"
check = "test crates/belljar-linux/src/procfs.rs::proc_cpuinfo_has_a_block_for_each_processor"

[[claim]]
id = "c91"
text = "A window of the text read in pieces keeps exactly the range the reader asked for"
check = "test crates/belljar-linux/src/procfs.rs::a_window_keeps_the_asked_range_of_the_text"

[[claim]]
id = "c92"
text = "Reading /proc/stat in small pieces gives each processor idle time for the time the world has run, and a read from the start or by pread gives the same text"
check = "test crates/belljar-linux/tests/procfs.rs::proc_stat_and_cpuinfo_name_each_processor_of_the_world"

[[claim]]
id = "c93"
text = "A file of /proc refuses a seek from its end and a write, and reports itself as a regular file anyone may read"
check = "test crates/belljar-linux/tests/procfs.rs::proc_stat_and_cpuinfo_name_each_processor_of_the_world"

[[claim]]
id = "c94"
text = "The files of /proc are read-only, and a path of /proc that the sentry does not make is not found"
check = "test crates/belljar-linux/tests/procfs.rs::the_files_of_proc_are_read_only_and_other_paths_are_not_made"

[[claim]]
id = "c95"
text = "/proc/meminfo gives the world's memory and what of it is free in Linux's format"
check = "test crates/belljar-linux/src/procfs.rs::proc_meminfo_gives_the_worlds_memory_in_linuxs_format"

[[claim]]
id = "c96"
text = "/proc/meminfo in a world gives its memory ceiling"
check = "test crates/belljar-hvf/tests/heap.rs::proc_meminfo_gives_the_memory_ceiling"

[[claim]]
id = "c97"
text = "A thread waiting in epoll_pwait wakes when another thread adds a ready entry to its set, or changes an entry with EPOLL_CTL_MOD to ask for what it is ready for"
check = "test crates/belljar-hvf/tests/events.rs::an_epoll_wait_ends_when_another_thread_adds_a_ready_entry_or_changes_one_to_ready"

[[claim]]
id = "c98"
text = "mount and umount2 are EPERM, whatever they name"
check = "test crates/belljar-linux/tests/events.rs::a_mount_and_an_unmount_are_refused_as_without_the_capability"
+++
# Descriptors, pipes and the calls that wait

## Context

A world runs Linux programs that share open files, talk through pipes and socket pairs, wait for events and watch files. Node's event loop, a shell's pipelines and `cargo`'s process starts all rest on these calls. The facts that limit the decision:

- A world reaches no network and no other world. A socket pair is connected to its other end only, inside the world, so it adds no access.
- Linux's rules for pipes are the model (`pipe(7)`): a pipe holds 64 KiB; a read of an empty pipe waits while a writer is open and gives 0 when none is; a write with no reader is `SIGPIPE`, then `EPIPE`; a blocking write of up to 4 KiB (`PIPE_BUF`) is written whole, and a larger one waits until every byte is written.
- Linux's default limit of open files is 1,024.
- The sentry is built on a 64 KiB stack at the start of every world, and the program cannot reach the sentry's memory. Large tables therefore live in the table apart from the sentry (`Processes`), a block of the sentry's area that the host zeroes after each world ([ADR as6z](2026-12-10-184358-as6z-processes-and-programs.md)). A record of zeroes is a free entry.
- A slot cannot borrow the image's bytes, because that table has no lifetime: a test keeps it beside the image, and the guest keeps it in a block of its own.
- Node's event loop is libuv's: each loop makes an epoll set, a pipe and an event counter, and waits in `epoll_pwait`. Each child process takes three socket pairs. A V8 JIT reads `CTR_EL0` and cleans and invalidates the cache lines of the code it writes.
- Every change a world makes goes through its layer ([ADR rncn](2026-12-10-165922-rncn-layer.md)). Nothing outside the world changes its files while it runs.
- carboy gives each entry a number, keeps it when the entry is renamed, and a number names an entry as Linux's inode does.
- Wait words (counters the host waits on) lie in the sentry's block, below the tables and outside the program's memory.

## Current State

### Descriptors and descriptions

- **A descriptor names a description; the description holds the open file.** `dup`, `dup2` (as `dup3` with no flags; the same descriptor answers itself), `dup3` and `F_DUPFD` add a name. `close` removes one, and the last closes the description. `close_range(first, last, flags)` closes every open descriptor of the span, or with `CLOSE_RANGE_CLOEXEC` marks them close-on-exec; `CLOSE_RANGE_UNSHARE` is accepted and changes nothing, as each process has its own table; a span backwards or another flag is `EINVAL`. `preadv2` reads into the first buffer that is not empty, as `readv` does, at its offset, or at the description's offset when that is -1; the hint flags (`RWF_HIPRI`, `DSYNC`, `SYNC`, `NOWAIT`, `APPEND`) change nothing and any other is `ENOTSUP`. The offset, the status flags (`O_APPEND`, `O_NONBLOCK`) and a layer file's path are the description's, so duplicates share them, for every kind of open file, a layer file and a device included. Close-on-exec is the descriptor's. `dup3` answers its errors in Linux's order, and takes `O_CLOEXEC` only.
- **1,024 descriptors for a process and 1,024 descriptions for the world,** as one number (`FDS`). `prlimit64` reports 1,024, and `EMFILE` is the answer past it. A limit a program sets is not carried.
- **A process's descriptors and close-on-exec marks are in its record only.** A descriptor is a `u16`: 0 is closed, otherwise the description's index plus one. A call from another process copies no descriptors. A process's end closes its own descriptors and frees only the descriptions it named. `execve` closes every marked descriptor, through the descriptions. An index of a description is a `u16` everywhere (descriptors, working folders, epoll entries).
- **The descriptions are in the table apart from the sentry.** A description whose count of names is 0 is free; the count is a `u32`, as 64 processes may each name one description 1,024 times. A new world starts with only the standard streams open.
- **A slot names its file by the image entry's number, not by its bytes.** A read, a seek from the end, a map of the file and a lock's size look the bytes up in the image by the number. A layer node opened while the layer had no change keeps a flag that its bytes are the image's. The sentry keeps the bytes of the image file last opened or read; an open has the entry from its lookup, so the reads that follow look nothing up.
- **The layer's zone for descriptions' paths is 4 MiB:** a path of `PATH_MAX` for each description (`LayerZone::PATHS_LEN`). The host sizes it from the constant and backs only the pages written.
- **The standard streams are descriptions,** `Stream(0)`, `Stream(1)` and `Stream(2)`, named by descriptors 0 to 2 at the start. A write to any descriptor naming `Stream(1)` or `Stream(2)` goes to the host with that stream's number, so the host and the ring ([ADR zyq4](2026-12-09-180331-zyq4-speed-ring-host-touched-memory-and-gates.md)) see only 1 and 2. A read of `Stream(0)` is the end of input. They close like any descriptor, and a new descriptor takes the lowest free number, 0 to 2 included, so a program can point 1 at a file or a pipe.

### Pipes

- **`pipe2` makes a pipe of 64 KiB:** two descriptions, a read end and a write end. The flags are `O_CLOEXEC` and `O_NONBLOCK`; any other is `EINVAL`. `O_NONBLOCK` is a status flag, set by `pipe2` or `F_SETFL`, and gives Linux's `EAGAIN`.
- **511 pipes in a world.** That is as many whole pipes as 1,024 descriptions hold (a pipe takes two; one with a single end open takes one), plus one, so the pipes' bits and the poll word's bit make 512. Past it the answer is `ENFILE`, and `ENOMEM` when the pool cannot back a block. A pipe lives while either end is open. A new pipe takes the lowest free index.
- **The pipes' records are in the table apart from the sentry.** What every call may look at stays in the sentry: the bits of pipes to wake, the poll word, and each thread's progress through a write. A slot names a pipe by a `u16`.
- **The buffers are in the sentry's own memory,** which the program cannot reach: 16 blocks of 2 MiB in the sentry's area, 32 pipes to a block (`PIPES_PER_BLOCK`), 32 MiB of addresses, after the threads' stacks. A block is backed when the first pipe in it is made and stays backed for the world, so a world with 32 pipes or fewer backs one block. The sentry's area has one level-2 table shared by every address space, so a block backed in one space is the same in all.
- **Reads and writes follow `pipe(7)`.** A read takes what is there, up to the count asked. A write of up to 4 KiB is whole; a larger blocking write goes in pieces, waits for room and answers the whole count once every byte is written, and never a short count. A `writev` takes up to 1,024 pieces (`UIO_MAXIOV`). With no reader open a write is `EPIPE`, after `SIGPIPE` ([ADR srkc](2026-12-10-224225-srkc-threads-locks-and-signals.md)). With `O_NONBLOCK`, an empty read and a write with no room are `EAGAIN`, and a large write may be short.
- **`fstat` describes a pipe** (`S_IFIFO`, mode 0600). `lseek` is `ESPIPE`. `F_GETPIPE_SZ` is 65,536; `F_SETPIPE_SZ` answers 65,536 for any size up to it and `EPERM` past it. `FIONREAD` gives the bytes waiting, on either end.
- **A call that must wait is carried out on the host, and asked again.** Each pipe has a counter of its changes, a word in the sentry's block. A read, a write or the close of an end adds one. A call that must wait answers `Step::Block`: a wait on that word for the value the sentry saw. The caller lets go of the sentry, has the host wait, and asks the same call again. The host reads the word from the sentry's block, which the program cannot write, and wakes when it has changed, so a change made in between is never missed. A change wakes the waiters only when some exist (`Sentry::wake_due`), and the caller carries out the wake after the call. A blocking write that waits partway keeps what it has written in its thread's record and goes on from there when asked again.
- **The wait words are 577:** 511 pipes, 64 processes, the lock word and the poll word, in 2,308 bytes below the tables. Const assertions in the sentry and in the host keep the words below the tables and the pipes' blocks inside the sentry's area and below the physmap.
- **The pipes to wake are a set of eight `u64`.** Bit `PIPES` is the poll word. The lowest bit set is woken first.

### Socket pairs

- **A pair is two pipes.** `socketpair(AF_UNIX, type, 0, sv)` makes two pipes and two descriptions of a new kind, `Slot::Socket { rx, tx }`: one end reads `rx` and writes `tx`, the other the reverse. The last close of a description closes both pipes' ends. So a read of a pair whose peer closed is 0, a send to one is `EPIPE` after `SIGPIPE`, a read of an empty one waits for a write or the peer's close, and dups, `fork` and close-on-exec work as for any description. A pair takes two of the 511 pipes, so at most 255 pairs exist at once, and a closed pair gives its pipes back.
- **The arguments.** The domain is `AF_UNIX` (`EAFNOSUPPORT` for another). The type is `SOCK_STREAM` or `SOCK_SEQPACKET`, with `SOCK_CLOEXEC` and `SOCK_NONBLOCK`; any other bit is `EINVAL`, any other type `ESOCKTNOSUPPORT`. The protocol is 0 (`EPROTONOSUPPORT`). A pair needs two free pipes (`ENFILE`), two descriptors and two descriptions (`EMFILE`). ADR em46 covers pathname streams and ADR nz4h covers external connections.
- **The calls.** `read`, `write` and `writev` are a pipe's. `recvfrom` and `sendto` with no address are `read` and `write` with `MSG_DONTWAIT` and, for `sendto`, `MSG_NOSIGNAL` (no `SIGPIPE`). `recvfrom` sets an address length it was given to 0. `sendto` with a destination is `EISCONN`. Any other flag is `ENOTSUP` (`MSG_PEEK`, `MSG_OOB`, `MSG_WAITALL`, `MSG_TRUNC`). `fstat` is a socket (`S_IFSOCK`, mode 0777); `lseek` and `pread` are `ESPIPE`; `FIONREAD` gives the bytes waiting; `getsockname` and `getpeername` give `AF_UNIX` and a length of 2 (no name). `fcntl(F_GETFL)` gives `O_RDWR`; the size calls of a pipe are `EBADF`. `recvfrom` and `sendto` on a descriptor that is not a socket are `ENOTSOCK`, on one not open `EBADF`.
- **Options and shutdown.** `getsockopt(SOL_SOCKET)` answers `SO_RCVBUF` and `SO_SNDBUF` with 65,536 and `SO_ERROR` with 0; any other option or level is `ENOPROTOOPT`; on a descriptor that is not a socket, `ENOTSOCK`. `shutdown(fd, how)`: `SHUT_RD` closes the reading side (a read is the end, the peer's write is `EPIPE`), `SHUT_WR` the writing side (the peer reads the end, a write is `EPIPE` after `SIGPIPE` unless `MSG_NOSIGNAL`), `SHUT_RDWR` both, any other `how` `EINVAL`. Twice changes nothing, and the last close closes only what is left. `setsockopt` is not carried.
- **Limits of pairs.** `SOCK_SEQPACKET` carries a byte stream, so a short receive leaves bytes for the next call. The sentry does not carry datagrams, `sendmsg`, `recvmsg`, descriptors in messages or netlink sockets.

### Waiting: ppoll and pselect6

- **One word for every poll.** A `poll` that finds nothing ready waits on a word of its own, the last of the wait words, which any change of any pipe, event counter or socket pair moves: bytes written or read, an end closed. A change while no poll waits writes nothing and wakes nobody (one flag tested). The word is the sentry's, and the program cannot wait or wake on it. The poll that wakes asks its call again and looks at the descriptors; a change that is not the one it waits for sends it back to wait.
- **The limit.** A poll with a limit waits for it at most. The give-up time, on the monotonic clock, is kept in the thread when the call first waits, and the call asked again waits for what is left. At its time it answers 0 events. A limit of zero never waits. A call that is answered forgets the time. No limit waits until a change. A poll of no descriptor waits for the time given.
- **A signal ends it.** A signal due is `EINTR` before the wait, and one sent while it waits cuts it short. It is never restarted, and an `EINTR` forgets the time. `ppoll`, `pselect6`, `epoll_pwait` and `epoll_pwait2` use their signal masks as [ADR srkc](2026-12-10-224225-srkc-threads-locks-and-signals.md) decides; a mask with a size other than 8 is `EINVAL`.
- **What a descriptor is ready for** is one function for `ppoll`, `pselect6` and epoll. A pipe's read end is readable with bytes and hung up with no writer; its write end is writable with room and in error with no reader. A socket is readable with bytes or with the peer gone, writable with room, hung up with the peer gone. A standard input is hung up, a standard output is writable, and a file or a folder is always ready. A counter and an epoll set are reported too (a set is readable when an entry is ready).
- **`pselect6` is answered.** It reads the time first, then the three sets, up to `nfds` bits each and at most 1,024. A set is read ready for `POLLIN`, a hang-up or an error, and written ready for `POLLOUT` or an error. Nothing in a world is an exception: no descriptor gives `POLLPRI`. A negative `nfds` is `EINVAL`, and `nfds` is truncated to an `int`. A time with 10^9 nanoseconds or more is `EINVAL`. A set, a time or a pair the program cannot read is `EFAULT`. A descriptor named and not open is `EBADF` and leaves the sets as they were. Its wait is `ppoll`'s; the sets are written back only with the answer, so a call asked again after a wake reads what the program asked. Its mask comes from the sixth argument's pair; a null pair or a null mask changes nothing.
- **`pselect6` and `ppoll` write the time left into their limit** when they return, whatever the answer, as Linux does. A limit the program cannot write is left as it is.
- **Not carried:** `select` and `poll` as separate calls on arm64 (a C library builds them on `pselect6` and `ppoll`).

### Event counters, epoll and other calls Node needs

- **Event counters.** `eventfd2(initval, flags)` makes a description of a new kind, `Slot::Event`, over one of 32 counters (`EVENTFDS`): a 64-bit count, with `EFD_SEMAPHORE`, `EFD_NONBLOCK` and `EFD_CLOEXEC`; any other flag is `EINVAL`, no counter left `ENFILE`. A write of 8 bytes adds (all ones is `EINVAL`); a read of 8 takes the count, or 1 for a semaphore; fewer than 8 bytes is `EINVAL`. A read of 0, or a write past `0xffff_ffff_ffff_fffe`, is `EAGAIN` without blocking, and otherwise waits. `fstat` is mode 0600, `lseek` is `ESPIPE`, `mmap` is `ENODEV`, `FIONREAD` is `ENOTTY`. `fcntl(F_GETFL)` is `O_RDWR`.
- **Epoll sets.** `epoll_create1(flags)` makes a description `Slot::Epoll` over one of 32 sets (`EPOLL_SETS`); the entries of every set are one table of 256 (`EPOLL_ENTRIES`). `epoll_ctl` follows Linux: `ADD`, `MOD` and `DEL` of an entry keyed by the descriptor and its description, with `EBADF`, `EINVAL` (not a set, the set itself, an unknown bit or operation, `EPOLLEXCLUSIVE` with `MOD`), `EEXIST`, `ENOENT` and `ENOSPC`. A pipe, a socket, a counter and a standard stream can be added. A file, a folder and a device are `EPERM`, as on Linux. A set in a set is `EINVAL`. The entry names the description, so a duplicate keeps it, and the last close of the description removes it from every set.
- **The wait.** `epoll_pwait` (a limit in milliseconds, negative for none) and `epoll_pwait2` (a `timespec`, null for none) write up to `maxevents` ready entries (1 to Linux's `EP_MAX_EVENTS`, else `EINVAL`) as aarch64's 16-byte `struct epoll_event`. An error and a hang-up are reported whether asked or not, and `EPOLLRDHUP` for a socket whose peer is gone. Entries are level-triggered by default. `EPOLLET` reports an entry again only when its description changed since its last report (each pipe, counter and link has a change counter), or when it is ready for something it was not ready for when the set was last looked at, as data that arrives on a link; a wait then watches a link only for what it is not ready for yet. An entry added, or changed with `MOD`, wakes a thread that waits on its set, which looks again, as Linux wakes it for an entry that is ready. `EPOLLONESHOT` reports once until `MOD`. With nothing ready the wait is the poll word's, with its limit kept across wakes; a signal cuts it short with `EINTR`.
- **A JIT's cache instructions are allowed.** `SCTLR_EL1` sets `UCT` (bit 15) and `UCI` (bit 26), as Linux does: a program reads `CTR_EL0` and cleans and invalidates caches by address. Stage-1 permissions still apply to `dc cvau`. `DZE` (`dc zva` for a program) stays clear.
- **`capget`.** The world's process holds no capability: versions 1 to 3 give zeroed sets (one or two); an unknown version is written back as version 3 with `EINVAL`, or 0 when no data is asked; a negative PID is `EINVAL`, one that names no process `ESRCH`. `capset` is not carried.
- **`mount` and `umount2` are `EPERM`,** whatever they name, as Linux refuses them to a process without `CAP_SYS_ADMIN`. A world has no table of mounts: its `/proc`, `/dev` and `/tmp` are the sentry's own. apk mounts `/proc` under the root it installs into, takes the refusal, and goes on.
- **io_uring is not there.** `io_uring_setup`, `io_uring_enter` and `io_uring_register` are `ENOSYS`, so libuv falls back to epoll and its thread pool. Only a call with a known fallback is refused this way: every other call with no answer ends the run with its number.
- **The Node root is the caller's.** belljar has no code for it. An opt-in test of the local 30-minute group runs Node on a root pinned by digest.
- **Not carried:** a fair order among more ready entries than `maxevents` (the first in the table are reported first).

### inotify

- **The three calls are answered.** `inotify_init1` takes `IN_NONBLOCK` and `IN_CLOEXEC` and gives a description (`Slot::Inotify`), shared by duplicates and by `fork` as every description is, and closed with its last name.
- **A watch names an entry by its number,** as Linux names an inode. `inotify_add_watch` resolves the path from the working folder, through the layer when there is one, following a symlink unless `IN_DONT_FOLLOW`; `IN_ONLYDIR` refuses a file with `ENOTDIR`. The same entry watched again by an instance gives the same `wd`, its mask replaced, or added to with `IN_MASK_ADD`; `IN_MASK_CREATE` refuses it with `EEXIST`. A mask with no event bit is `EINVAL`. `wd`s count up from 1 in each instance. `IN_ONESHOT` ends a watch after its first event.
- **Events come from the world's own changes,** to a watch on the folder that holds the entry (with the entry's name) and to a watch on the entry itself (with none), with `IN_ISDIR` for a folder:

  | Change | The folder's watch | The entry's watch |
  |---|---|---|
  | A file, folder or symlink made (`openat` with `O_CREAT`, `mkdirat`, `symlinkat`) | `IN_CREATE` | |
  | A write, a truncation (`write`, `pwrite64`, `ftruncate`, `openat` with `O_TRUNC`) | `IN_MODIFY` | `IN_MODIFY` |
  | A mode or a time set (`fchmod`, `fchmodat`, `utimensat`) | `IN_ATTRIB` | `IN_ATTRIB` |
  | The last close of a description opened to write | `IN_CLOSE_WRITE` | `IN_CLOSE_WRITE` |
  | A removal (`unlinkat`) | `IN_DELETE` | `IN_DELETE_SELF`, then `IN_IGNORED`, and the watch ends |
  | A rename (`renameat2`) | `IN_MOVED_FROM` on the old folder, `IN_MOVED_TO` on the new, one cookie | `IN_MOVE_SELF`; an entry it replaced gets `IN_DELETE_SELF` and `IN_IGNORED` |
  | `inotify_rm_watch` | | `IN_IGNORED`, and the watch ends |

  **Not made:** `IN_ACCESS`, `IN_OPEN` and `IN_CLOSE_NOWRITE` (a read makes no event), `IN_ATTRIB` for `fchown` (it changes nothing in a world), and `IN_UNMOUNT`. A watch may ask for them and gets none. A file removed while open gets `IN_DELETE_SELF` at the removal, where Linux waits for its last close. The host's changes make no event.
- **Limits:** 32 instances in a world (`EMFILE` past them), 8,192 watches (`ENOSPC`), and 32 KiB of events for each instance; past that, one `IN_Q_OVERFLOW` (wd -1), and later events are lost. An event equal to the last one not yet read is merged with it.
- **Storage.** The watches and the queues are in one block of the sentry's area, after the spaces' records, backed at the first `inotify_init1` (`Memory::watch_area`, 1,179,648 bytes). A world that never watches backs nothing, and a change in it tests one counter. The instances' small state (queue lengths, the next `wd`) is in the sentry, so `poll` and epoll read it without the block. A change looks at the watches only when a 1,024-bit filter of the watched numbers holds its folder's or its entry's.
- **Reading** gives whole records (`wd`, `mask`, `cookie`, `len`, then the name padded with zeroes to a multiple of 16) into the buffer, and `EINVAL` when the first does not fit. An empty queue is `EAGAIN` for an instance with `IN_NONBLOCK`, and otherwise waits on the poll word. `poll` and epoll see an instance readable while it holds an event; `FIONREAD` gives the bytes queued.

### /proc/stat, /proc/cpuinfo and /proc/meminfo

- **The sentry makes three files of `/proc`:** `/proc/stat`, `/proc/cpuinfo` and `/proc/meminfo`, by their absolute paths, as it makes the devices of `/dev`. A descriptor of one is a slot of its own kind, with its offset. Any other path of `/proc` is the image's.
- **Their text is made at each read, from the world's machine,** for the range asked: no buffer holds the whole file. `pread64` and `lseek` from the start or the offset work; `lseek` from the end is `EINVAL`. `fstat` gives a regular file of size 0 that anyone may read. A write is `EBADF`, an open for writing `EACCES`, a `faccessat` for writing `EACCES`.
- **`/proc/stat`** has the summed `cpu` line, a `cpuN` line for each processor the world tells the program it has, then `intr`, `ctxt`, `btime` (the world's start, from its clock), `processes` (every `clone` since the start, threads too), `procs_running`, `procs_blocked` and `softirq`. No processor time is counted, so every tick since the start, in `USER_HZ` of 100, is idle: a program that works out a use from two reads finds 0%, not a division by zero.
- **`/proc/cpuinfo`** has a block for each processor: `processor`, `BogoMIPS` (from the counter's frequency: 48.00 at 24 MHz), a `Features` line with the names of the features `AT_HWCAP` and `AT_HWCAP2` tell, in Linux's order ([ADR as6z](2026-12-10-184358-as6z-processes-and-programs.md)), and an implementer and part of 0. It is the processor the world defines ([ADR 4bc4](2026-12-09-124338-4bc4-belljar-product.md)), not the host's.
- **`/proc/meminfo`** gives the world's memory and what of it is free, as `sysinfo` does ([ADR 2qux](2026-12-10-105108-2qux-guest-memory.md)), in Linux's lines of kB: `MemTotal`, `MemFree` and `MemAvailable` (the same), and zero for the buffers, the cache, the swap and the shared memory a world has none of. `free` and programs that size themselves to the memory read it.

## Consequences

- A program can point its standard streams at a file or a pipe, and duplicates share their offset as on Linux. `exec >file`, `2>&1`, pipelines and `$(…)` work.
- A world holds 1,024 open files for a process and 1,024 descriptions in all, as Linux's default. The `Sentry` value is smaller, and a call from another process copies no descriptors.
- A harness on Node runs up to 63 commands at once. The world's 64 processes are the limit ([ADR as6z](2026-12-10-184358-as6z-processes-and-programs.md)), not the pipes.
- `cargo` can start a process and wait for its output: its `socketpair`, its wait in `recvfrom` and `ppoll`. bash's `read -t`, `select` in a C program and make's jobserver can wait.
- Node runs in a world: its event loop, V8's code, the thread pool, worker threads, child processes with their output, signals and status, `fs.watch`, and `os.cpus()`.
- A world that uses more than 32 pipes holds up to 30 MiB more of pool memory for its buffers until it ends. A world that never watches, or never makes a counter or a set, pays nothing for them.
- The table apart from the sentry holds the descriptions and the pipes' records, in a block the host zeroes after each world.
- A world whose only thread waits on a pipe that it alone could write waits for ever, as on Linux, where no other process or signal could end it.
- Pollers wake on a change of any pipe, counter or socket, so a world with many pollers and busy unrelated pipes does extra work.
- Message boundaries are lost on socket pairs: a program that relies on one send being one receive gets a stream.
- The files of `/proc` say nothing of the host: no processor time, no model, no features. Every `openat` that names no device looks at six bytes more of its path.
- A program may clean and invalidate its own cache lines and read the cache geometry, as on Linux. The geometry is the host's, so a machine definition that hides it would trap `CTR_EL0` again and answer a fixed value.
- inotify differs from Linux in these ways: no event for a read, an open or a close with no write, and none for `fchown`; `IN_DELETE_SELF` comes at the removal of a file still open; 32 instances, not 128.
- A world that watches backs one more 2 MiB block of the sentry's area, of which the watches and queues take 1.13 MiB.
- A memory that holds the pipes' bytes (`SliceMemory::with_pipes`) needs 32 MiB for them, and `Memory` has a method `watch_area`, with a default that has no area. The guest's sentry sizes its buffers from the constants.

## Alternatives considered

- **Keep a copy of the open file in each descriptor, and copy changes to its duplicates.** Every change to an offset would search every descriptor, and a layer file's path would be stored twice.
- **Pipes in the program's memory.** The program could read and change another end's bytes and the counter that governs the waits.
- **A buffer of 4 KiB per pipe in the sentry's block.** Linux takes 64 KiB at once, and a writer of more than 4 KiB would wait on every page.
- **A counter the host keeps per pipe, changed by a call from the sentry.** Each change would cost a crossing, and the counter would need a protocol to stay equal to the sentry's state.
- **A blocking write that answers the part that fits, as a short count.** `pipe(7)` says it waits until every byte is written, and a program may rely on it.
- **Pipe buffers that grow a page at a time.** Each write would have to check for and back pages. A whole block for 32 buffers needs no check after the first pipe.
- **255 pipes, or pipes from the pool with no fixed number.** 255 serves 42 commands, not the 63 the processes allow; a pool with no fixed number needs a table to find a pipe and a range of wait words of its own.
- **Descriptions apart from descriptors, as two numbers.** Linux's limit is per process, 1,024; one number keeps the tests and the schema simple.
- **Keep the slots' borrowed bytes and give the table a lifetime,** or **name a file's bytes by their place in the image.** The table would borrow its own neighbour; the sentry has the image only through carboy's `Image`, which gives no place for the bytes, and an image on a base has two places.
- **Look the bytes up at each read, with nothing kept.** Simplest, but it slows `read_and_seek` and the walk past their gates.
- **Keep the running process's descriptors in the sentry.** Each call from another process would copy 4 KiB.
- **A new kind of ring with message boundaries for `SOCK_SEQPACKET`.** A second ring, a second set of waits and wakes, and nothing in the gate's trace needs the boundaries. Rejected.
- **Keep `socketpair` as `EACCES`,** or **one pipe for both directions.** `cargo` does not start a process without a pair; a pipe has one reader end and one writer end, so two directions need two.
- **A list of waiters for each pipe,** so a change wakes only its own pollers. Rejected while no measurement shows the extra wakes of the one poll word cost.
- **A wait word per polled descriptor, or per epoll set.** A futex waits on one word, and waiting on several needs a new host call; a change would have to find the sets that hold its description. One word that every change moves needs neither.
- **Poll by sleeping in short steps and looking again.** It wastes the machine and adds the step to every wake.
- **Answer epoll with `ENOSYS`.** libuv has no fallback from epoll on Linux.
- **Emulate `CTR_EL0` and the cache instructions in the sentry.** Each cache line a JIT cleans would cost a trap, and V8 cleans every page of code it writes.
- **A mount that succeeds and changes nothing.** apk would unmount it after, and a program that checks for its files would find the world's own where it asked for another. Rejected for the refusal a process without the capability gets.
- **Answer every call with no answer `ENOSYS`.** A program would get a wrong answer where it expects a working call, silently.
- **Answer `pselect6` with `ENOSYS`, or leave the limit unwritten.** bash's `read -t` would fail, and glibc's `select` would report the whole time as left after a wait.
- **Watch paths, not numbers.** A watch would not follow a rename, and a folder renamed would lose the watches under it.
- **The watches in the sentry's block.** 8,192 watches and 32 queues do not fit in the 68 KiB left there.
- **Answer `inotify_init1` with `ENOSYS`.** libuv would fail `fs.watch`, and chokidar would fall back to polling every file with `stat`.
- **Events from the host's changes too.** Rejected: nothing outside the world changes its files while it runs.
- **The `/proc` files in the image,** or **the host's own `/proc/cpuinfo` and times.** In the image the text is fixed when the image is made; the host's would show through against the machine definition, and macOS has no such files.
- **A buffer for the whole text of a `/proc` file at each read.** 64 processors' `/proc/cpuinfo` is about 9 KiB on the sentry's stack, where a call's frame is kept under 9 KiB.
- **Real processor times in `/proc/stat`.** A world counts no time per processor, and the host's would show the host.
- **An edge from the change counter alone.** An async runtime that reads once, gets less than it asked, and waits for the next edge, as tokio does, never had the next data reported, and a wait that started before an entry was added slept on. Rejected for the counter together with the readiness last seen, and a wake at `ADD` and `MOD`.
