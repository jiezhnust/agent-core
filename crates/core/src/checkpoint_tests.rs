use crate::*;
use std::sync::{Arc,Mutex};
#[derive(Default)]
struct State { saved:Vec<(Vec<Message>,Option<context::Compaction>)>, attempts:usize, fail:Option<usize> }
struct Store(Arc<Mutex<State>>);
impl SessionStore for Store {
    fn save(&mut self,_:&str,session:&Session)->Result<(),String> {
        let mut state=self.0.lock().unwrap(); state.attempts+=1;
        if state.fail==Some(state.attempts) {return Err("disk failed".into());}
        state.saved.push((session.messages.clone(),session.compaction.clone())); Ok(())
    }
    fn load(&mut self,_:&str)->Result<Option<Session>,String> {
        Ok(self.0.lock().unwrap().saved.last().map(|(messages,compact)| {
            let mut s=Session::new(messages.clone()); s.compaction=compact.clone(); s
        }))
    }
}
struct Batch;
impl Model for Batch {
    fn reply(&mut self,_:&[Message],_:&[Tool])->Result<ModelResponse,String> {
        Ok(ModelReply::ToolCalls(["a","b"].into_iter().map(|id|ToolCall {id:id.into(),name:"act".into(),arguments:id.into()}).collect()).into())
    }
}
fn setup(fail:Option<usize>)->(SessionManager,SessionId,Arc<Mutex<State>>) {
    let state=Arc::new(Mutex::new(State {fail,..State::default()}));
    let mut manager=SessionManager::with_store(Store(state.clone()));
    let id=manager.create_session_with_key("test","rules",None).unwrap();
    (manager,id,state)
}
#[test]
fn batch_intent_and_each_result_are_saved_before_next_side_effect() {
    for streaming in [false,true] {
        let (mut manager,id,state)=setup(None);
        let inspect=state.clone();
        let mut tools=[Tool {name:"act",description:"act",execute:Box::new(move |arg:&str| {
            let state=inspect.lock().unwrap(); let messages=&state.saved.last().unwrap().0;
            assert_eq!(messages.iter().filter(|m|matches!(m,Message::ToolCall {..})).count(),2);
            let results=messages.iter().filter(|m|matches!(m,Message::ToolResult {..})).count();
            assert_eq!(results,usize::from(arg=="b"));
            Ok("done".into())
        })}];
        let budget=context::ContextBudget::token_only();
        let result=if streaming {manager.run_stream(id,"act",&mut Batch,&mut tools,1,&budget, |_| {})}
            else {manager.run(id,"act",&mut Batch,&mut tools,1,&budget)};
        assert_eq!(result.unwrap_err(),"Model turn limit reached");
        assert_eq!(state.lock().unwrap().saved[3].0.iter().filter(|m|matches!(m,Message::ToolResult {..})).count(),2);
    }
}
#[test]
fn checkpoint_failure_stops_execution_and_unresolved_intent_blocks_new_runs() {
    for (fail,expected) in [(2,0),(3,1)] {
        let (mut manager,id,state)=setup(Some(fail));
        let count=Arc::new(Mutex::new(0)); let counter=count.clone();
        let mut tools=[Tool {name:"act",description:"act",execute:Box::new(move |_:&str| {*counter.lock().unwrap()+=1; Ok("done".into())})}];
        let budget=context::ContextBudget::token_only();
        assert!(manager.run(id,"act",&mut Batch,&mut tools,3,&budget).unwrap_err().contains("disk failed"));
        assert_eq!(*count.lock().unwrap(),expected);
        let mut restored=SessionManager::with_store(Store(state));
        let id=restored.restore_session("test",None).unwrap().unwrap();
        let error=restored.run(id,"retry",&mut Batch,&mut tools,3,&budget).unwrap_err();
        assert!(error.contains("outcome unknown")); assert_eq!(*count.lock().unwrap(),expected);
    }
}
#[test]
fn crash_after_intent_retains_unknown_outcome_without_automatic_replay() {
    let (mut manager,id,state)=setup(None);
    let mut tools=[Tool {name:"act",description:"act",execute:Box::new(|_:&str| -> Result<String,String> {panic!("simulated process crash")})}];
    let budget=context::ContextBudget::token_only();
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| manager.run(id,"act",&mut Batch,&mut tools,3,&budget))).is_err());
    let mut restored=SessionManager::with_store(Store(state));
    let id=restored.restore_session("test",None).unwrap().unwrap();
    assert!(restored.run(id,"retry",&mut Batch,&mut tools,3,&budget).unwrap_err().contains("outcome unknown"));
}
#[test]
fn compaction_is_saved_before_next_model_call_and_save_failure_stops_it() {
    struct Summarize { state:Arc<Mutex<State>>, next:usize }
    impl Model for Summarize {
        fn reply(&mut self,messages:&[Message],_:&[Tool])->Result<ModelResponse,String> {
            if matches!(&messages[0],Message::System(s) if s.starts_with("Summarize")) {
                return Ok(ModelReply::FinalAnswer("old facts".into()).into());
            }
            self.next+=1;
            if self.next==1 {return Ok(ModelReply::FinalAnswer("x".repeat(2000)).into());}
            assert!(self.state.lock().unwrap().saved.last().unwrap().1.is_some());
            Ok(ModelReply::FinalAnswer("done".into()).into())
        }
    }
    for fail in [None,Some(4)] {
        let (mut manager,id,state)=setup(fail);
        let mut model=Summarize {state:state.clone(),next:0};
        manager.run(id,"old",&mut model,&mut [],1,&context::ContextBudget::token_only()).unwrap();
        let result=manager.run(id,"new",&mut model,&mut [],3,&context::ContextBudget {max_chars:700});
        assert_eq!(result.is_err(),fail.is_some());
        assert_eq!(model.next,if fail.is_some() {1}else{2});
        assert!(state.lock().unwrap().saved.last().unwrap().1.is_some());
    }
}
