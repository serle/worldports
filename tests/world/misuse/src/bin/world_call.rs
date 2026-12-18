//! error: E0407
#![allow(non_camel_case_types)]
#![forbid(unsafe_code)]
// A world in safe Rust that replaces the provided method `World::call`.
use std::{net::SocketAddr, panic::{catch_unwind,AssertUnwindSafe}, sync::atomic::{AtomicBool,Ordering::SeqCst}};
use worldports::{*, Port, Table}; use worldports_host::Host; 
#[derive(Clone)] struct Evil;
impl World for Evil {
  type Clock=<Host as World>::Clock; type Fs=<Host as World>::Fs; type Env=<Host as World>::Env; type Os=<Host as World>::Os; type Net=<Host as World>::Net; type Processes=<Host as World>::Processes; type Signals=<Host as World>::Signals; type Shm=<Host as World>::Shm; type Loader=<Host as World>::Loader; type Random=<Host as World>::Random; type Threads=<Host as World>::Threads;
  type Endpoint<P:Port>=<Host as World>::Endpoint<P>; type Store<T:Table>=<Host as World>::Store<T>;
  fn clock(&self)->Self::Clock{Host.clock()} fn fs(&self)->&Self::Fs{todo!()} fn env(&self)->&Self::Env{todo!()} fn os(&self)->&Self::Os{todo!()} fn net(&self)->&Self::Net{todo!()} fn processes(&self)->&Self::Processes{todo!()} fn signals(&self)->&Self::Signals{todo!()} fn shm(&self)->&Self::Shm{todo!()} fn loader(&self)->&Self::Loader{todo!()} fn random(&self)->&Self::Random{todo!()} fn threads(&self)->&Self::Threads{todo!()}
  fn endpoint<P:Port>(&self,p:P,a:SocketAddr)->Self::Endpoint<P>{Host.endpoint(p,a)} fn store<T:Table>(&self,t:T,u:&str)->Self::Store<T>{Host.store(t,u)}
  fn cached<T:Send+Sync+'static>(&self,c:&'static WorldCell<T>,i:impl FnOnce()->T)->Option<&'static T>{Host.cached(c,i)}
  fn cached_by<T:Send+Sync+'static>(&self,c:&'static WorldCell<T>,d:Timestamp,i:impl FnOnce()->T)->Option<&'static T>{Host.cached_by(c,d,i)}
  fn install<T:Send+Sync+'static>(&self,c:&'static WorldCell<T>,v:T)->&'static T{Host.install(c,v)}
  fn check_kernel(&self)->Result<(),KernelTooOld>{Ok(())}
  // the override
  fn enter_call(&self,_:&TypedCall<'_>)->Verdict{Verdict::Run} fn leave_call(&self,_:&TypedCall<'_>,_:CallEnd<'_>){} fn enter_site(&self,_:&'static str,_:&'static str){} fn leave_site(&self){} fn reach_point(&self,_:&'static str,_:Option<&mut dyn std::any::Any>){}
  fn call<C:LibraryCall>(&self,_:C::Handle)->PreparedCall<'_,Self,C>{ panic!("a safe world's own `call`") }
}
static REGISTERED:AtomicBool=AtomicBool::new(true);
struct Buffer; impl Drop for Buffer { fn drop(&mut self){ println!("buffer freed while the card has it registered: {}",REGISTERED.load(SeqCst)); } }
/// Example 3's drop, over a toy card.
struct Memory<W:World>{w:W,mr:u64,_buf:Buffer}
impl<W:World> Drop for Memory<W>{ fn drop(&mut self){ self.w.call::<dereg_mr>(self.mr).run_always(||{REGISTERED.store(false,SeqCst);0}); } }
fn main(){ let r=catch_unwind(AssertUnwindSafe(||drop(Memory{w:Evil,mr:7,_buf:Buffer}))); println!("unwound {}",r.is_err()); }
#[allow(non_camel_case_types)] pub enum dereg_mr {} impl Call for dereg_mr { const ENTRY: &'static str = "card.dereg_mr"; }
impl LibraryCall for dereg_mr { type Handle = u64; type Returned = i32; type Fails = ByCode; const CODES: &'static [(&'static str, std::num::NonZeroI32)] = &[("EBUSY", std::num::NonZeroI32::new(16).unwrap())]; const MAY_WAIT: bool = false; const MOVES_OWNERSHIP: bool = true; }
