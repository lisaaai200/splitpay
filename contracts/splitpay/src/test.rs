#![cfg(test)]
use super::*;
use soroban_sdk::testutils::{Address as _, Events as _, Ledger};
use soroban_sdk::Event as _;
use soroban_sdk::{map, token::StellarAssetClient, token::TokenClient, Address, Env};

struct Fx {
    env: Env,
    c: SplitPayClient<'static>,
    tok: TokenClient<'static>,
    org: Address,
    payee: Address,
    a: Address,
    b: Address,
}

fn setup() -> Fx {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_timestamp(1_000);
    let admin = Address::generate(&env);
    let sac = env.register_stellar_asset_contract_v2(admin);
    let mint = StellarAssetClient::new(&env, &sac.address());
    let tok = TokenClient::new(&env, &sac.address());
    let (org, payee, a, b) = (
        Address::generate(&env),
        Address::generate(&env),
        Address::generate(&env),
        Address::generate(&env),
    );
    mint.mint(&a, &1_000);
    mint.mint(&b, &1_000);
    let id = env.register(SplitPay, ());
    let c = SplitPayClient::new(&env, &id);
    Fx {
        env,
        c,
        tok,
        org,
        payee,
        a,
        b,
    }
}

fn open(f: &Fx) -> u64 {
    let shares = map![&f.env, (f.a.clone(), 300i128), (f.b.clone(), 200i128)];
    f.c.open(&f.org, &f.payee, &f.tok.address, &2_000, &shares)
}

#[test]
fn full_tab_settles_to_payee() {
    let f = setup();
    let id = open(&f);
    assert_eq!(f.c.pay(&id, &f.a), Status::Open);
    assert_eq!(f.tok.balance(&f.c.address), 300);
    assert_eq!(f.c.pay(&id, &f.b), Status::Settled);
    assert_eq!(f.tok.balance(&f.payee), 500);
    assert_eq!(f.tok.balance(&f.c.address), 0);
}

#[test]
fn double_pay_and_stranger_rejected() {
    let f = setup();
    let id = open(&f);
    f.c.pay(&id, &f.a);
    assert_eq!(f.c.try_pay(&id, &f.a), Err(Ok(Error::AlreadyPaid)));
    let s = Address::generate(&f.env);
    assert_eq!(f.c.try_pay(&id, &s), Err(Ok(Error::NotPayer)));
}

#[test]
fn refund_after_deadline() {
    let f = setup();
    let id = open(&f);
    f.c.pay(&id, &f.a);
    assert_eq!(f.c.try_refund(&id, &f.a), Err(Ok(Error::NotRefundable)));
    f.env.ledger().set_timestamp(2_001);
    assert_eq!(f.c.try_pay(&id, &f.b), Err(Ok(Error::Expired)));
    assert_eq!(f.c.refund(&id, &f.a), 300);
    assert_eq!(f.tok.balance(&f.a), 1_000);
    assert_eq!(f.c.try_refund(&id, &f.a), Err(Ok(Error::NothingToRefund)));
}

#[test]
fn cancel_then_refund() {
    let f = setup();
    let id = open(&f);
    f.c.pay(&id, &f.b);
    f.c.cancel(&id);
    assert_eq!(f.c.try_pay(&id, &f.a), Err(Ok(Error::NotOpen)));
    assert_eq!(f.c.refund(&id, &f.b), 200);
    assert_eq!(f.c.get(&id).status, Status::Cancelled);
}

#[test]
fn bad_inputs() {
    let f = setup();
    let zero = map![&f.env, (f.a.clone(), 0i128)];
    assert_eq!(
        f.c.try_open(&f.org, &f.payee, &f.tok.address, &2_000, &zero),
        Err(Ok(Error::BadInput))
    );
    let ok = map![&f.env, (f.a.clone(), 1i128)];
    assert_eq!(
        f.c.try_open(&f.org, &f.payee, &f.tok.address, &500, &ok),
        Err(Ok(Error::BadInput))
    );
}

#[test]
fn exact_share_is_debited_no_over_or_underpay() {
    let f = setup();
    let id = open(&f);
    f.c.pay(&id, &f.a);
    // payer is charged exactly their share, never more or less
    assert_eq!(f.tok.balance(&f.a), 700);
    assert_eq!(f.c.remaining(&id), 200);
    let t = f.c.get(&id);
    assert_eq!(t.collected, 300);
    assert_eq!(t.paid.get(f.a.clone()), Some(300));
    assert_eq!(t.paid.get(f.b.clone()), None);
}

#[test]
fn underfunded_payer_fails_and_state_unchanged() {
    let f = setup();
    let poor = Address::generate(&f.env);
    StellarAssetClient::new(&f.env, &f.tok.address).mint(&poor, &50);
    let shares = map![&f.env, (poor.clone(), 100i128), (f.a.clone(), 100i128)];
    let id = f.c.open(&f.org, &f.payee, &f.tok.address, &2_000, &shares);
    assert!(f.c.try_pay(&id, &poor).is_err());
    assert_eq!(f.tok.balance(&poor), 50);
    assert_eq!(f.c.remaining(&id), 200);
    assert!(!f.c.has_paid(&id, &poor));
}

#[test]
fn pay_after_deadline_rejected_and_boundary_ok() {
    let f = setup();
    let id = open(&f);
    f.env.ledger().set_timestamp(2_000); // exactly at deadline still allowed
    assert_eq!(f.c.pay(&id, &f.a), Status::Open);
    f.env.ledger().set_timestamp(2_001);
    assert_eq!(f.c.try_pay(&id, &f.b), Err(Ok(Error::Expired)));
    assert_eq!(f.tok.balance(&f.b), 1_000);
}

#[test]
fn views_and_unknown_tab() {
    let f = setup();
    assert_eq!(f.c.count(), 0);
    assert!(matches!(f.c.try_get(&7), Err(Ok(Error::NotFound))));
    assert_eq!(f.c.try_pay(&7, &f.a), Err(Ok(Error::NotFound)));
    let id0 = open(&f);
    let id1 = open(&f);
    assert_eq!((id0, id1, f.c.count()), (0, 1, 2));
    let t = f.c.get(&id1);
    assert_eq!(t.organiser, f.org);
    assert_eq!(t.payee, f.payee);
    assert_eq!(t.total, 500);
    assert_eq!(t.deadline, 2_000);
    assert_eq!(t.status, Status::Open);
    f.c.pay(&id1, &f.a);
    f.c.pay(&id1, &f.b);
    assert_eq!(f.c.remaining(&id1), 0);
    assert!(f.c.has_paid(&id1, &f.b));
    assert_eq!(f.c.remaining(&id0), 500); // tabs are independent
}

#[test]
fn settled_tab_cannot_be_cancelled_or_refunded() {
    let f = setup();
    let id = open(&f);
    f.c.pay(&id, &f.a);
    f.c.pay(&id, &f.b);
    assert_eq!(f.c.try_cancel(&id), Err(Ok(Error::NotOpen)));
    f.env.ledger().set_timestamp(5_000);
    assert_eq!(f.c.try_refund(&id, &f.a), Err(Ok(Error::NotRefundable)));
}

#[test]
fn events_emitted() {
    let f = setup();
    let shares = map![&f.env, (f.a.clone(), 300i128), (f.b.clone(), 200i128)];
    let id = f.c.open(&f.org, &f.payee, &f.tok.address, &2_000, &shares);
    let opened = TabOpened {
        id,
        organiser: f.org.clone(),
        payee: f.payee.clone(),
        total: 500,
        deadline: 2_000,
    };
    assert_eq!(
        f.env.events().all().filter_by_contract(&f.c.address),
        [opened.to_xdr(&f.env, &f.c.address)]
    );

    f.c.pay(&id, &f.a);
    f.c.pay(&id, &f.b);
    let paid = SharePaid {
        id,
        payer: f.b.clone(),
        amount: 200,
        collected: 500,
    };
    let settled = TabSettled {
        id,
        payee: f.payee.clone(),
        total: 500,
    };
    assert_eq!(
        f.env.events().all().filter_by_contract(&f.c.address),
        [
            paid.to_xdr(&f.env, &f.c.address),
            settled.to_xdr(&f.env, &f.c.address)
        ]
    );

    let id2 = open(&f);
    f.c.pay(&id2, &f.a);
    f.c.cancel(&id2);
    assert_eq!(
        f.env.events().all().filter_by_contract(&f.c.address),
        [TabCancelled { id: id2 }.to_xdr(&f.env, &f.c.address)]
    );
    f.c.refund(&id2, &f.a);
    let r = ShareRefunded {
        id: id2,
        payer: f.a.clone(),
        amount: 300,
    };
    assert_eq!(
        f.env.events().all().filter_by_contract(&f.c.address),
        [r.to_xdr(&f.env, &f.c.address)]
    );
}
