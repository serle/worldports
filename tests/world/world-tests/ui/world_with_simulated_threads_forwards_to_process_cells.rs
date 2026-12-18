use std::net::SocketAddr;

use world_tests::SimThreads;
use worldports::{CallEnd, TypedCall, Verdict, Cells, NoEnv, NoFs, NoLoader, NoNet, NoOs, NoProcesses, NoRandom, NoShm, NoSignals, Port, Table, Timestamp, World, WorldCell};
use worldports_host::{Host, ManualClock};

/// A hand-written world under a simulator's threads, keeping its values in the process's cells.
#[derive(Clone)]
struct Simulated;

impl World for Simulated {
    type Clock = ManualClock;
    type Fs = NoFs;
    type Env = NoEnv;
    type Os = NoOs;
    type Net = NoNet;
    type Processes = NoProcesses;
    type Signals = NoSignals;
    type Shm = NoShm;
    type Loader = NoLoader;
    type Random = NoRandom;
    type Threads = SimThreads;
    type Endpoint<P: Port> = <Host as World>::Endpoint<P>;
    type Store<T: Table> = <Host as World>::Store<T>;

    fn enter_call(&self, _: &TypedCall<'_>) -> Verdict {
        Verdict::Run
    }
    fn leave_call(&self, _: &TypedCall<'_>, _: CallEnd<'_>) {}
    fn enter_site(&self, _: &'static str, _: &'static str) {}
    fn leave_site(&self) {}
    fn reach_point(&self, _: &'static str, _: Option<&mut dyn core::any::Any>) {}

    fn clock(&self) -> ManualClock {
        ManualClock::at("2026-12-11T14:30:00Z")
    }
    fn fs(&self) -> &NoFs {
        &NoFs
    }
    fn env(&self) -> &NoEnv {
        &NoEnv
    }
    fn os(&self) -> &NoOs {
        &NoOs
    }
    fn net(&self) -> &NoNet {
        &NoNet
    }
    fn processes(&self) -> &NoProcesses {
        &NoProcesses
    }
    fn signals(&self) -> &NoSignals {
        &NoSignals
    }
    fn shm(&self) -> &NoShm {
        &NoShm
    }
    fn loader(&self) -> &NoLoader {
        &NoLoader
    }
    fn random(&self) -> &NoRandom {
        &NoRandom
    }
    fn threads(&self) -> &SimThreads {
        &SimThreads
    }
    fn endpoint<P: Port>(&self, port: P, addr: SocketAddr) -> Self::Endpoint<P> {
        Host.endpoint(port, addr)
    }
    fn store<T: Table>(&self, table: T, url: &str) -> Self::Store<T> {
        Host.store(table, url)
    }
    fn cached<T: Send + Sync + 'static>(&self, cell: &'static WorldCell<T>, init: impl FnOnce() -> T) -> Option<&'static T> {
        Cells::PROCESS.cached(self, cell, init)
    }
    fn cached_by<T: Send + Sync + 'static>(&self, cell: &'static WorldCell<T>, deadline: Timestamp, init: impl FnOnce() -> T) -> Option<&'static T> {
        Cells::PROCESS.cached_by(self, cell, deadline, init)
    }
    fn install<T: Send + Sync + 'static>(&self, cell: &'static WorldCell<T>, value: T) -> &'static T {
        Cells::PROCESS.install(self, cell, value)
    }
}

fn main() {}
