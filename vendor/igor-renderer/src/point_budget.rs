//! Hard camera sample budget, before spatial/GPU rejection.
//! Requests are ordered near-to-far. Reserve coverage before buying detail.
#[derive(Clone,Copy)]
pub(super) struct Request<'a>{
 pub counts:&'a [usize],
 pub desired:usize,
 pub weight:u64,
}
#[derive(Debug)]
pub(super) struct Allocation{
 pub levels:Vec<Option<usize>>,
 pub requested:u64,
 pub minimum:u64,
 pub selected:u64,
 pub degraded:usize,
 pub omitted:usize,
}
fn count(r:&Request<'_>,level:usize)->u64{r.counts[level] as u64}
pub(super) fn allocate(requests:&[Request<'_>],budget:u64)->Allocation{
 let requested=requests.iter().map(|r|count(r,r.desired)).sum::<u64>();
 let minimum=requests.iter().map(|r|*r.counts.last().unwrap() as u64).sum::<u64>();
 let mut out=Allocation{levels:vec![None;requests.len()],requested,minimum,selected:0,degraded:0,omitted:0};
 if budget==0||requested<=budget{
  for (slot,r) in out.levels.iter_mut().zip(requests){*slot=Some(r.desired);}
  out.selected=requested;
  return out;
 }
 // If the coarsest levels cannot all fit, retain nearer trees first.
 // With a normal budget this reserves at least one full LOD for every tree.
 for (slot,r) in out.levels.iter_mut().zip(requests){
  let coarsest=r.counts.len()-1;
  let cost=count(r,coarsest);
  if cost<=budget-out.selected{
   *slot=Some(coarsest);
   out.selected+=cost;
  }
 }
 let extra=budget-out.selected;
 let demand=requests.iter().zip(&out.levels).filter_map(|(r,l)|l.map(|l|{
  u128::from(count(r,r.desired)-count(r,l))*u128::from(r.weight.max(1))
 })).sum::<u128>();
 if demand>0&&extra>0{
  // Distribute the discretionary budget by weighted screen-LOD demand.
  // Weights are bounded and near-to-far; no full-detail tree can consume
  // the coverage reserved for the rest of the forest.
  for (r,slot) in requests.iter().zip(out.levels.iter_mut()){
   let Some(base)=*slot else{continue;};
   let cost=count(r,base);
   let want=count(r,r.desired)-cost;
   let share=(u128::from(extra)*u128::from(want)*u128::from(r.weight.max(1))/demand).min(u128::from(want)) as u64;
   let quota=cost+share;
   let level=(r.desired..=base).find(|&l|count(r,l)<=quota).unwrap_or(base);
   out.selected+=count(r,level)-cost;
   *slot=Some(level);
  }
  // Recover unused quota caused by discrete LODs. Upgrade one level per
  // tree per round, in near-to-far order, without crossing the hard cap.
  // Usually only one or two rounds fit; never degrade an existing choice.
  loop{
   let mut changed=false;
   for (r,slot) in requests.iter().zip(out.levels.iter_mut()){
    let Some(level)=*slot else{continue;};
    if level<=r.desired{continue;}
    let delta=count(r,level-1)-count(r,level);
    if delta<=budget-out.selected{
     out.selected+=delta;*slot=Some(level-1);changed=true;
    }
   }
   if !changed||out.selected==budget{break;}
  }
 }
 out.degraded=requests.iter().zip(&out.levels).filter(|(r,l)|l.is_some_and(|l|l>r.desired)).count();
 out.omitted=out.levels.iter().filter(|l|l.is_none()).count();
 debug_assert!(out.selected<=budget);
 out
}

/// Per-placement state, independent of the frame-local owner ID.
#[derive(Clone,Copy,Debug)]
pub(super) struct History{
 pub level:usize,
 pub pending:usize,
 pub streak:u8,
 pub last_seen:u64,
}
/// Stabilize allocation while preserving the original hard budget. A new
/// finer level must be requested for six consecutive frames. Coarsening is
/// immediate if needed to fit, but retain the previous level if slack allows.
pub(super) fn stabilize(requests:&[Request<'_>],budget:u64,a:&mut Allocation,history:&mut [Option<History>],frame:u64)->(usize,usize){
 let targets=a.levels.clone();
 let mut held=0;let mut changed=0;
 for ((r,level),prev) in requests.iter().zip(a.levels.iter_mut()).zip(history.iter_mut()){
  let Some(target)=*level else{*prev=None;continue;};
  let Some(old)=*prev else{continue;};
  if old.level>=r.counts.len()||old.last_seen.saturating_add(1)!=frame{*prev=None;continue;}
  if target<old.level{
   let streak=if old.pending==target{old.streak.saturating_add(1)}else{1};
   if streak<6{
    let keep=old.level;
    a.selected-=count(r,target)-count(r,keep);
    *level=Some(keep);held+=1;
   }
  }
 }
 // Reuse slack left by delayed upgrades to avoid unnecessary downgrades.
 // Never violate budget and never reinsert omitted trees.
 for ((r,level),prev) in requests.iter().zip(a.levels.iter_mut()).zip(history.iter()){
  let (Some(target),Some(old))=(*level,*prev) else{continue;};
  if old.level<target&&old.level>=r.desired&&target-old.level==1{
   let cost=count(r,old.level)-count(r,target);
   if budget==0||cost<=budget.saturating_sub(a.selected){
    a.selected+=cost;*level=Some(old.level);held+=1;
   }
  }
 }
 for (((level,target),prev),r) in a.levels.iter().zip(targets).zip(history.iter_mut()).zip(requests){
  let (Some(level),Some(target))=(*level,target) else{*prev=None;continue;};
  let old=*prev;
  if old.is_some_and(|o|o.level!=level){changed+=1;}
  let streak=if target<level{
   old.filter(|o|o.pending==target).map_or(1,|o|o.streak.saturating_add(1))
  }else{0};
  debug_assert!(level<r.counts.len());
  *prev=Some(History{level,pending:target,streak,last_seen:frame});
 }
 a.degraded=requests.iter().zip(&a.levels).filter(|(r,l)|l.is_some_and(|l|l>r.desired)).count();
 debug_assert!(budget==0||a.selected<=budget);
 (changed,held)
}

#[cfg(test)]
mod tests{
 use super::*;
 const LEVELS:[usize;5]=[1600,800,400,200,100];
 fn req(desired:usize,weight:u64)->Request<'static>{Request{counts:&LEVELS,desired,weight}}
 fn check(a:&Allocation,r:&[Request<'_>],budget:u64){
  let actual=a.levels.iter().zip(r).map(|(l,r)|l.map_or(0,|l|{assert!(l>=r.desired);count(r,l)})).sum::<u64>();
  assert_eq!(a.selected,actual);
  if budget!=0{assert!(actual<=budget);}
 }
 #[test]fn no_pressure_keeps_requested_levels(){
  let r=[req(0,4),req(3,1)];for budget in [0,1800,2000]{
   let a=allocate(&r,budget);assert_eq!(a.levels,vec![Some(0),Some(3)]);check(&a,&r,budget);
  }
 }
 #[test]fn budget_reserves_coverage_and_prefers_near(){
  let r=[req(0,4),req(0,2),req(0,1),req(0,1)];
  let a=allocate(&r,1400);check(&a,&r,1400);
  assert_eq!(a.omitted,0);assert!(a.levels[0]<=a.levels[3]);assert!(a.degraded>0);
 }
 #[test]fn impossible_coverage_is_explicit(){
  let r=[req(0,4),req(1,2),req(2,1)];
  let a=allocate(&r,250);check(&a,&r,250);
  assert_eq!(a.levels,vec![Some(4),Some(4),None]);assert_eq!(a.omitted,1);
 }
 #[test]fn mixed_models_and_very_large_requests_stay_under_cap(){
  let dense=[60_000_000,30_000_000,15_000_000,7_500_000,1_000_000,1000,250];
  let r:Vec<_>=(0..13500).map(|i|if i<8{Request{counts:&dense,desired:0,weight:4}}else{req(i%5,1)}).collect();
  let a=allocate(&r,20_000_000);check(&a,&r,20_000_000);assert_eq!(a.omitted,0);
 }
 #[test]fn alternating_upgrades_do_not_flicker(){
  let r=[req(0,1)];let mut h=[None];
  let mut a=allocate(&r,400);stabilize(&r,400,&mut a,&mut h,1);
  assert_eq!(a.levels,vec![Some(2)]);
  for frame in 2..20{
   let cap=if frame%2==0{800}else{400};
   let mut a=allocate(&r,cap);stabilize(&r,cap,&mut a,&mut h,frame);
   assert_eq!(a.levels,vec![Some(2)]);check(&a,&r,cap);
  }
  for frame in 20..26{
   let mut a=allocate(&r,800);stabilize(&r,800,&mut a,&mut h,frame);
   check(&a,&r,800);
   if frame==25{assert_eq!(a.levels,vec![Some(1)]);}
  }
 }
 #[test]fn sudden_pressure_keeps_hard_cap(){
  let r=[req(0,4),req(0,1)];let mut h=[None,None];
  let mut a=allocate(&r,3200);stabilize(&r,3200,&mut a,&mut h,1);
  let mut a=allocate(&r,400);stabilize(&r,400,&mut a,&mut h,2);check(&a,&r,400);
  assert_eq!(a.omitted,0);
 }
 #[test]fn exact_minimum_and_empty(){
  let r=[req(0,4),req(0,1)];let a=allocate(&r,200);assert_eq!(a.levels,vec![Some(4),Some(4)]);check(&a,&r,200);
  assert_eq!(allocate(&[],1).selected,0);
 }
}
