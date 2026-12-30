use crate::*;
use std::sync::{Arc,atomic::{AtomicUsize,Ordering}};

struct Rejecting { attempts:usize, summaries:usize, twice:bool, unrelated:bool, partial:bool }
impl Model for Rejecting {
    fn error_kind(&self,error:&str)->ModelErrorKind {
        if error=="too large" {ModelErrorKind::ContextLimit} else {ModelErrorKind::Other}
    }
    fn reply(&mut self,messages:&[Message],tools:&[Tool])->Result<ModelResponse,String> {
        if matches!(&messages[0],Message::System(s) if s.starts_with("Summarize")) {
            assert!(tools.is_empty()); self.summaries+=1;
            return Ok(ModelReply::FinalAnswer("Earlier task completed".into()).into());
        }
        self.attempts+=1;
        match self.attempts {
            1=>Ok(ModelReply::ToolCalls(vec![ToolCall {id:"a".into(),name:"act".into(),arguments:"{}".into()}]).into()),
            2=>Err(if self.unrelated {"network failed"}else{"too large"}.into()),
            _ if self.twice=>Err("too large".into()),
            _=>{
                assert!(messages.iter().any(|m| matches!(m,Message::ToolResult {id,..} if id=="a")));
                Ok(ModelReply::FinalAnswer("done".into()).into())
            }
        }
    }
    fn stream(&mut self,messages:&[Message],tools:&[Tool],on_text:&mut dyn FnMut(&str))->Result<ModelResponse,String> {
        if self.partial && self.attempts==1 {on_text("partial");}
        self.reply(messages,tools)
    }
}
fn scenario(twice:bool,unrelated:bool,partial:bool,stream:bool) {
    let original=vec![Message::System("rules".into()),Message::User("old".into()),
        Message::Assistant("old answer".into()),Message::User("act now".into())];
    let mut session=Session::new(original.clone());
    let executions=Arc::new(AtomicUsize::new(0)); let counter=executions.clone();
    let mut tools=[Tool {name:"act",description:"act",execute:Box::new(move |_:&str| {
        counter.fetch_add(1,Ordering::SeqCst); Ok("executed".into())
    })}];
    let mut model=Rejecting {attempts:0,summaries:0,twice,unrelated,partial};
    let budget=context::ContextBudget::token_only();
    let result=if stream {run_stream(&mut session,&mut model,&mut tools,6,&budget, |_| {})}
        else {run(&mut session,&mut model,&mut tools,6,&budget)};
    assert_eq!(executions.load(Ordering::SeqCst),1);
    assert_eq!(&session.messages[..original.len()],original.as_slice());
    assert_eq!(model.summaries,usize::from(!unrelated && !partial));
    assert_eq!(model.attempts,if unrelated||partial {2}else{3});
    if twice||unrelated||partial {assert!(result.is_err());} else {
        result.unwrap(); assert_eq!(session.messages.last(),Some(&Message::Assistant("done".into())));
    }
}
#[test] fn recovers_once_in_sync_and_streaming_without_replaying_tools(){for stream in [false,true]{scenario(false,false,false,stream);}}
#[test] fn second_rejection_stops(){scenario(true,false,false,true);}
#[test] fn unrelated_error_does_not_compact(){scenario(false,true,false,true);}
#[test] fn partial_stream_is_not_retried(){scenario(false,false,true,true);}
#[test]
fn no_compactable_history_returns_original_rejection() {
    struct Reject;
    impl Model for Reject {
        fn error_kind(&self,_:&str)->ModelErrorKind {ModelErrorKind::ContextLimit}
        fn reply(&mut self,_:&[Message],_:&[Tool])->Result<ModelResponse,String> {Err("too large".into())}
    }
    let mut session=Session::new(vec![Message::User("first request".into())]);
    assert_eq!(run(&mut session,&mut Reject,&mut [],3,&context::ContextBudget::token_only()).unwrap_err(),"too large");
    assert!(session.compaction.is_none());
    assert_eq!(session.messages.len(),1);
}
