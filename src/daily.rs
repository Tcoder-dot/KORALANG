use super::{valid_action_name, valid_name};
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_ID: AtomicU64 = AtomicU64::new(0);
const SECONDS_PER_DAY: u64 = 24 * 60 * 60;

pub(super) fn utc_day() -> io::Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() / SECONDS_PER_DAY)
        .map_err(io::Error::other)
}

pub(super) struct TotalsLock {
    _lock_file: File,
    totals_path: PathBuf,
    day: u64,
    totals: HashMap<String, u64>,
    helper_totals: HashMap<(String, String), u64>,
}

impl TotalsLock {
    pub(super) fn acquire(rules_path: &Path, day: u64) -> io::Result<Self> {
        let totals_path = appended_path(rules_path, ".kora-totals");
        let lock_path = appended_path(&totals_path, ".lock");
        let lock_file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|error| {
                file_error(
                    &lock_path,
                    "cannot open lock file",
                    "check that its directory exists and is writable",
                    error,
                )
            })?;
        lock_file.lock().map_err(|error| {
            file_error(
                &lock_path,
                "cannot lock file",
                "check file permissions and whether the filesystem supports locks",
                error,
            )
        })?;
        let mut lock = Self {
            _lock_file: lock_file,
            totals_path,
            day,
            totals: HashMap::new(),
            helper_totals: HashMap::new(),
        };
        let totals = read_totals(&lock.totals_path, day).map_err(|error| {
            file_error(
                &lock.totals_path,
                "cannot read totals file",
                "check its format and read permissions; do not delete it just to reset the cap",
                error,
            )
        })?;
        lock.totals = totals.actions;
        lock.helper_totals = totals.helpers;
        Ok(lock)
    }

    pub(super) fn used(&self, action: &str) -> u64 {
        self.totals.get(action).copied().unwrap_or(0)
    }

    pub(super) fn helper_used(&self, helper: &str, action: &str) -> u64 {
        self.helper_totals
            .get(&(helper.to_string(), action.to_string()))
            .copied()
            .unwrap_or(0)
    }

    pub(super) fn record(&mut self, action: &str, amount: u64) -> io::Result<()> {
        self.record_approval(action, amount, true, None, false)
    }

    pub(super) fn record_approval(
        &mut self,
        action: &str,
        amount: u64,
        record_parent: bool,
        helper: Option<&str>,
        record_helper: bool,
    ) -> io::Result<()> {
        let parent_total = if record_parent {
            Some(self.used(action).checked_add(amount).ok_or_else(|| {
                file_error(
                    &self.totals_path,
                    "cannot update totals file",
                    "check the existing total and requested amount",
                    io::Error::other("daily total overflow"),
                )
            })?)
        } else {
            None
        };
        let helper_key = helper
            .filter(|_| record_helper)
            .map(|helper| (helper.to_string(), action.to_string()));
        let helper_total = if let Some(key) = &helper_key {
            Some(
                self.helper_totals
                    .get(key)
                    .copied()
                    .unwrap_or(0)
                    .checked_add(amount)
                    .ok_or_else(|| {
                        file_error(
                            &self.totals_path,
                            "cannot update totals file",
                            "check the existing total and requested amount",
                            io::Error::other("daily total overflow"),
                        )
                    })?,
            )
        } else {
            None
        };

        if let Some(total) = parent_total {
            self.totals.insert(action.to_string(), total);
        }
        if let (Some(key), Some(total)) = (helper_key, helper_total) {
            self.helper_totals.insert(key, total);
        }
        write_totals(
            &self.totals_path,
            self.day,
            &self.totals,
            &self.helper_totals,
        )
        .map_err(|error| {
            file_error(
                &self.totals_path,
                "cannot write totals file",
                "check write permissions and available disk space",
                error,
            )
        })
    }

    pub(super) fn release(self) -> io::Result<()> {
        let lock_path = appended_path(&self.totals_path, ".lock");
        self._lock_file.unlock().map_err(|error| {
            file_error(
                &lock_path,
                "cannot unlock file",
                "check file permissions and filesystem health",
                error,
            )
        })
    }
}

fn file_error(path: &Path, operation: &str, guidance: &str, error: io::Error) -> io::Error {
    io::Error::other(format!(
        "{operation} {}: {error}; {guidance}",
        path.display()
    ))
}

fn appended_path(path: &Path, suffix: &str) -> PathBuf {
    let mut value: OsString = path.as_os_str().to_owned();
    value.push(suffix);
    PathBuf::from(value)
}

struct StoredTotals {
    actions: HashMap<String, u64>,
    helpers: HashMap<(String, String), u64>,
}

fn read_totals(path: &Path, day: u64) -> io::Result<StoredTotals> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(StoredTotals {
                actions: HashMap::new(),
                helpers: HashMap::new(),
            })
        }
        Err(error) => return Err(error),
    };
    let mut lines = contents.lines();
    let stored_day = lines
        .next()
        .and_then(|line| line.parse::<u64>().ok())
        .ok_or_else(|| io::Error::other("corrupt totals file header"))?;
    if stored_day > day {
        return Err(io::Error::other(
            "totals file is dated after the current UTC day",
        ));
    }
    let mut totals = StoredTotals {
        actions: HashMap::new(),
        helpers: HashMap::new(),
    };
    for line in lines {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields.as_slice() {
            [action, amount] => {
                let amount = amount
                    .parse::<u64>()
                    .map_err(|_| io::Error::other("corrupt totals file entry"))?;
                if !valid_action_name(action) || totals.actions.contains_key(*action) {
                    return Err(io::Error::other("corrupt totals file entry"));
                }
                totals.actions.insert((*action).to_string(), amount);
            }
            ["helper", helper, action, amount] => {
                let amount = amount
                    .parse::<u64>()
                    .map_err(|_| io::Error::other("corrupt totals file entry"))?;
                let key = ((*helper).to_string(), (*action).to_string());
                if !valid_name(helper)
                    || !valid_action_name(action)
                    || totals.helpers.contains_key(&key)
                {
                    return Err(io::Error::other("corrupt totals file entry"));
                }
                totals.helpers.insert(key, amount);
            }
            _ => return Err(io::Error::other("corrupt totals file entry")),
        }
    }
    if stored_day == day {
        Ok(totals)
    } else {
        Ok(StoredTotals {
            actions: HashMap::new(),
            helpers: HashMap::new(),
        })
    }
}

fn write_totals(
    path: &Path,
    day: u64,
    totals: &HashMap<String, u64>,
    helper_totals: &HashMap<(String, String), u64>,
) -> io::Result<()> {
    let temporary_path = appended_path(
        path,
        &format!(
            ".tmp.{}.{}",
            std::process::id(),
            TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ),
    );
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary_path)?;
        writeln!(file, "{day}")?;
        let mut actions: Vec<_> = totals.iter().collect();
        actions.sort_unstable_by_key(|(action, _)| action.as_str());
        for (action, amount) in actions {
            writeln!(file, "{action} {amount}")?;
        }
        let mut helpers: Vec<_> = helper_totals.iter().collect();
        helpers.sort_unstable_by_key(|((helper, action), _)| (helper.as_str(), action.as_str()));
        for ((helper, action), amount) in helpers {
            writeln!(file, "helper {helper} {action} {amount}")?;
        }
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary_path, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary_path);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::super::{approve_with_daily_limit, decide_with_daily_limit, Decision};
    use super::TotalsLock;
    use std::fs;
    use std::io::Cursor;
    use std::path::PathBuf;
    use std::sync::{Arc, Barrier};
    use std::thread;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir()
                .join(format!("koralang-daily-{}-{unique}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn rules_path(&self) -> PathBuf {
            self.0.join("rules.kora")
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn records_exact_cap_and_resets_on_next_day() {
        let directory = TestDir::new();
        let rules = directory.rules_path();
        let mut lock = TotalsLock::acquire(&rules, 10).unwrap();
        lock.record("refund", 200).unwrap();
        lock.release().unwrap();

        let lock = TotalsLock::acquire(&rules, 10).unwrap();
        assert_eq!(lock.used("refund"), 200);
        lock.release().unwrap();

        let lock = TotalsLock::acquire(&rules, 11).unwrap();
        assert_eq!(lock.used("refund"), 0);
        lock.release().unwrap();
    }

    #[test]
    fn enforces_daily_cap_and_plain_checks_do_not_record() {
        let directory = TestDir::new();
        let rules_path = directory.rules_path();
        let source = "agent A\nrefund can 200, ask 500, 200 a day\n";

        assert_eq!(
            decide_with_daily_limit(source, &rules_path, "refund", Some(200)).unwrap(),
            Decision::Can
        );
        let mut input = Cursor::new(b"");
        let mut output = Vec::new();
        assert_eq!(
            approve_with_daily_limit(
                source,
                &rules_path,
                "refund",
                Some(200),
                &mut input,
                &mut output,
                true,
            )
            .unwrap(),
            Decision::Can
        );
        assert_eq!(
            decide_with_daily_limit(source, &rules_path, "refund", Some(1)).unwrap(),
            Decision::Ask
        );
    }

    #[test]
    fn amount_over_cap_can_be_human_approved_without_counting() {
        let directory = TestDir::new();
        let rules_path = directory.rules_path();
        let source = "agent A\nrefund can 500, ask 600, 200 a day\n";
        let mut input = Cursor::new(b"yes\n");
        let mut output = Vec::new();
        assert_eq!(
            approve_with_daily_limit(
                source,
                &rules_path,
                "refund",
                Some(201),
                &mut input,
                &mut output,
                true,
            )
            .unwrap(),
            Decision::Can
        );

        let mut input = Cursor::new(b"");
        let mut output = Vec::new();
        assert_eq!(
            approve_with_daily_limit(
                source,
                &rules_path,
                "refund",
                Some(200),
                &mut input,
                &mut output,
                true,
            )
            .unwrap(),
            Decision::Can
        );
    }

    #[test]
    fn cap_exhaustion_without_an_ask_limit_denies() {
        let directory = TestDir::new();
        let rules_path = directory.rules_path();
        let source = "agent A\nrefund can 200, 100 a day\n";
        let mut input = Cursor::new(b"yes\n");
        let mut output = Vec::new();
        assert_eq!(
            approve_with_daily_limit(
                source,
                &rules_path,
                "refund",
                Some(101),
                &mut input,
                &mut output,
                true,
            )
            .unwrap(),
            Decision::Never
        );
        assert!(output.is_empty());
    }

    #[test]
    fn rejects_corrupt_totals() {
        let directory = TestDir::new();
        let rules = directory.rules_path();
        fs::write(directory.0.join("rules.kora.kora-totals"), "broken\n").unwrap();
        assert!(TotalsLock::acquire(&rules, 10).is_err());
    }

    #[test]
    fn keeps_and_reuses_existing_lock_file() {
        let directory = TestDir::new();
        let rules = directory.rules_path();
        let lock_path = directory.0.join("rules.kora.kora-totals.lock");
        fs::write(&lock_path, b"").unwrap();

        TotalsLock::acquire(&rules, 10).unwrap().release().unwrap();

        assert!(lock_path.exists());
    }

    #[test]
    fn rejects_a_totals_file_from_a_later_day() {
        let directory = TestDir::new();
        let rules = directory.rules_path();
        fs::write(
            directory.0.join("rules.kora.kora-totals"),
            "11\nrefund 50\n",
        )
        .unwrap();

        let error = TotalsLock::acquire(&rules, 10).err().unwrap();

        assert!(error.to_string().contains("after the current UTC day"));
    }

    #[test]
    fn concurrent_approvals_cannot_both_fit_under_cap() {
        let directory = TestDir::new();
        let rules = directory.0.join("rules.kora");
        let source = "agent A\nrefund can 200, ask 500, 200 a day\n";
        let barrier = Arc::new(Barrier::new(3));
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let rules = rules.clone();
                let barrier = Arc::clone(&barrier);
                let source = source.to_string();
                thread::spawn(move || {
                    barrier.wait();
                    let mut input = Cursor::new(b"");
                    let mut output = Vec::new();
                    approve_with_daily_limit(
                        &source,
                        &rules,
                        "refund",
                        Some(101),
                        &mut input,
                        &mut output,
                        false,
                    )
                    .ok()
                })
            })
            .collect();
        barrier.wait();
        let results: Vec<_> = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect();
        assert!(results.iter().all(Option::is_some));
        let allowed_count = results
            .iter()
            .filter(|decision| **decision == Some(Decision::Can))
            .count();
        assert_eq!(allowed_count, 1);
        assert_eq!(
            results
                .iter()
                .filter(|decision| **decision == Some(Decision::Never))
                .count(),
            1
        );

        let lock = TotalsLock::acquire(&rules, super::super::daily::utc_day().unwrap()).unwrap();
        assert_eq!(lock.used("refund"), 101);
        lock.release().unwrap();
    }
}
