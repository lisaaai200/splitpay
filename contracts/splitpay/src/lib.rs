//! SplitPay: group-bill escrow on Soroban.
//! An organiser opens a tab with fixed shares in one token (e.g. USDC SAC).
//! Each payer pays their share into escrow; when the last share lands the
//! total goes to the payee automatically. If the deadline passes (or the
//! organiser cancels) before it is full, every payer can claim a refund.
#![no_std]
use soroban_sdk::{
    contract, contracterror, contractevent, contractimpl, contracttype, token, Address, Env, Map,
};

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum Error {
    NotFound = 1,
    NotPayer = 2,
    AlreadyPaid = 3,
    NotOpen = 4,
    Expired = 5,
    NotRefundable = 6,
    NothingToRefund = 7,
    BadInput = 8,
    NotOrganiser = 9,
}

#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    Open,
    Settled,
    Cancelled,
}

#[contracttype]
#[derive(Clone, Debug)]
pub struct Tab {
    pub organiser: Address,
    pub payee: Address,
    pub token: Address,
    pub deadline: u64,
    pub shares: Map<Address, i128>, // payer -> amount owed
    pub paid: Map<Address, i128>,   // payer -> amount currently escrowed
    pub total: i128,
    pub collected: i128,
    pub status: Status,
}

// ---- events (topics: [event_name, tab_id]) ----

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TabOpened {
    #[topic]
    pub id: u64,
    pub organiser: Address,
    pub payee: Address,
    pub total: i128,
    pub deadline: u64,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SharePaid {
    #[topic]
    pub id: u64,
    pub payer: Address,
    pub amount: i128,
    pub collected: i128,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TabSettled {
    #[topic]
    pub id: u64,
    pub payee: Address,
    pub total: i128,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TabCancelled {
    #[topic]
    pub id: u64,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShareRefunded {
    #[topic]
    pub id: u64,
    pub payer: Address,
    pub amount: i128,
}

#[contracttype]
enum Key {
    Next,
    Tab(u64),
}

const TTL_MIN: u32 = 100_000;
const TTL_EXT: u32 = 500_000;

fn load(env: &Env, id: u64) -> Result<Tab, Error> {
    let k = Key::Tab(id);
    let t: Tab = env.storage().persistent().get(&k).ok_or(Error::NotFound)?;
    env.storage().persistent().extend_ttl(&k, TTL_MIN, TTL_EXT);
    Ok(t)
}
fn save(env: &Env, id: u64, t: &Tab) {
    env.storage().persistent().set(&Key::Tab(id), t);
}

#[contract]
pub struct SplitPay;

#[contractimpl]
impl SplitPay {
    /// Open a tab. Returns its id.
    pub fn open(
        env: Env,
        organiser: Address,
        payee: Address,
        token: Address,
        deadline: u64,
        shares: Map<Address, i128>,
    ) -> Result<u64, Error> {
        organiser.require_auth();
        if shares.is_empty() || deadline <= env.ledger().timestamp() {
            return Err(Error::BadInput);
        }
        let mut total: i128 = 0;
        for (_, amt) in shares.iter() {
            if amt <= 0 {
                return Err(Error::BadInput);
            }
            total = total.checked_add(amt).ok_or(Error::BadInput)?;
        }
        let id: u64 = env.storage().instance().get(&Key::Next).unwrap_or(0);
        env.storage().instance().set(&Key::Next, &(id + 1));
        env.storage().instance().extend_ttl(TTL_MIN, TTL_EXT);
        TabOpened {
            id,
            organiser: organiser.clone(),
            payee: payee.clone(),
            total,
            deadline,
        }
        .publish(&env);
        let tab = Tab {
            organiser,
            payee,
            token,
            deadline,
            shares,
            paid: Map::new(&env),
            total,
            collected: 0,
            status: Status::Open,
        };
        save(&env, id, &tab);
        Ok(id)
    }

    /// Pay your share. Settles to the payee when the tab becomes full.
    pub fn pay(env: Env, id: u64, payer: Address) -> Result<Status, Error> {
        payer.require_auth();
        let mut t = load(&env, id)?;
        if t.status != Status::Open {
            return Err(Error::NotOpen);
        }
        if env.ledger().timestamp() > t.deadline {
            return Err(Error::Expired);
        }
        let owed = t.shares.get(payer.clone()).ok_or(Error::NotPayer)?;
        if t.paid.get(payer.clone()).unwrap_or(0) > 0 {
            return Err(Error::AlreadyPaid);
        }
        let tk = token::Client::new(&env, &t.token);
        tk.transfer(&payer, &env.current_contract_address(), &owed);
        t.paid.set(payer.clone(), owed);
        t.collected += owed;
        SharePaid {
            id,
            payer,
            amount: owed,
            collected: t.collected,
        }
        .publish(&env);
        if t.collected == t.total {
            tk.transfer(&env.current_contract_address(), &t.payee, &t.total);
            t.status = Status::Settled;
            TabSettled {
                id,
                payee: t.payee.clone(),
                total: t.total,
            }
            .publish(&env);
        }
        save(&env, id, &t);
        Ok(t.status)
    }

    /// Organiser can cancel an open tab; payers then claim refunds.
    pub fn cancel(env: Env, id: u64) -> Result<(), Error> {
        let mut t = load(&env, id)?;
        t.organiser.require_auth();
        if t.status != Status::Open {
            return Err(Error::NotOpen);
        }
        t.status = Status::Cancelled;
        save(&env, id, &t);
        TabCancelled { id }.publish(&env);
        Ok(())
    }

    /// Refund after cancel, or after the deadline if the tab never filled.
    pub fn refund(env: Env, id: u64, payer: Address) -> Result<i128, Error> {
        payer.require_auth();
        let mut t = load(&env, id)?;
        let refundable = t.status == Status::Cancelled
            || (t.status == Status::Open && env.ledger().timestamp() > t.deadline);
        if !refundable {
            return Err(Error::NotRefundable);
        }
        let amt = t.paid.get(payer.clone()).unwrap_or(0);
        if amt <= 0 {
            return Err(Error::NothingToRefund);
        }
        t.paid.set(payer.clone(), 0);
        t.collected -= amt;
        save(&env, id, &t);
        token::Client::new(&env, &t.token).transfer(&env.current_contract_address(), &payer, &amt);
        ShareRefunded {
            id,
            payer,
            amount: amt,
        }
        .publish(&env);
        Ok(amt)
    }

    /// Full tab state.
    pub fn get(env: Env, id: u64) -> Result<Tab, Error> {
        load(&env, id)
    }

    /// Amount still missing before the tab settles (0 once settled).
    pub fn remaining(env: Env, id: u64) -> Result<i128, Error> {
        let t = load(&env, id)?;
        Ok(if t.status == Status::Settled {
            0
        } else {
            t.total - t.collected
        })
    }

    /// Whether `payer` currently has their share escrowed (or settled).
    pub fn has_paid(env: Env, id: u64, payer: Address) -> Result<bool, Error> {
        let t = load(&env, id)?;
        Ok(t.paid.get(payer).unwrap_or(0) > 0)
    }

    /// Number of tabs ever opened (ids are 0..count).
    pub fn count(env: Env) -> u64 {
        env.storage().instance().get(&Key::Next).unwrap_or(0)
    }
}

#[cfg(test)]
mod test;
