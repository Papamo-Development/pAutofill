PRAGMA foreign_keys=ON;
    PRAGMA busy_timeout=5000;
    CREATE TABLE IF NOT EXISTS owners (id INTEGER PRIMARY KEY, token_hash TEXT NOT NULL UNIQUE);
    CREATE TABLE IF NOT EXISTS accounts (subject TEXT PRIMARY KEY, owner INTEGER UNIQUE NOT NULL REFERENCES owners(id));
    CREATE TABLE IF NOT EXISTS account_sessions (token_hash TEXT PRIMARY KEY, owner INTEGER NOT NULL REFERENCES owners(id), expires INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS browser_owners (owner INTEGER PRIMARY KEY REFERENCES owners(id));
    CREATE TABLE IF NOT EXISTS aliases (
      owner INTEGER NOT NULL REFERENCES owners(id), origin TEXT NOT NULL,
      address TEXT NOT NULL UNIQUE, PRIMARY KEY(owner, origin)
    );
-- An account's connected inbox is an alias whose origin is 'inbox:' and the email address.
CREATE TABLE IF NOT EXISTS verified_inboxes (
    address TEXT PRIMARY KEY REFERENCES aliases(address) ON DELETE CASCADE
  );
CREATE TABLE IF NOT EXISTS plus_sessions (
    token_hash TEXT PRIMARY KEY REFERENCES account_sessions(token_hash) ON DELETE CASCADE
  );
  CREATE TABLE IF NOT EXISTS authenticator_vaults (
    owner INTEGER PRIMARY KEY REFERENCES owners(id), revision INTEGER NOT NULL, ciphertext TEXT NOT NULL
  );
