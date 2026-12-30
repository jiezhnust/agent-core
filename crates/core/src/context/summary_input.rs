//! Lossy, explicitly labelled input for the summarizer only. Never edits history.
use crate::{Message, Model, CancellationToken};
use super::{ContextBudget, ContextUsage};

fn fits(request: &[Message], model: &impl Model, usage: &ContextUsage, budget: &ContextBudget) -> Result<bool, String> {
    match budget.check(request).and_then(|_| usage.check_request(model, request, &[]).map(|_| ())) {
        Ok(()) => Ok(true),
        Err(e) if e.starts_with("Context character budget exceeded:") || e.starts_with("Estimated input token budget exceeded:") => Ok(false),
        Err(e) => Err(e),
    }
}
fn shortened(text: &str, cap: usize) -> String {
    let mut chars = text.chars();
    let mut out: String = chars.by_ref().take(cap).collect();
    if chars.next().is_some() { out.push_str(" [TRUNCATED]"); }
    out
}
fn line(message: &Message, cap: usize) -> String {
    match message {
        Message::System(s) => format!("system: {}", shortened(s,cap)),
        Message::User(s) => format!("user: {}", shortened(s,cap)),
        Message::Assistant(s) => format!("assistant: {}", shortened(s,cap)),
        Message::ToolCall {id,name,arguments} => format!("call {} {}: {}",shortened(id,cap),shortened(name,cap),shortened(arguments,cap)),
        Message::ToolResult {id,name,result} => {
            let (status,text) = match result {Ok(s)=>("ok",s),Err(s)=>("error",s)};
            format!("result {} {} {status}: {}",shortened(id,cap),shortened(name,cap),shortened(text,cap))
        }
    }
}
pub(super) fn prepare(request: Vec<Message>, prefix: usize, model: &impl Model,
    usage: &ContextUsage, budget: &ContextBudget, cancel: &CancellationToken) -> Result<Vec<Message>,String> {
    cancel.check()?;
    if fits(&request,model,usage,budget)? { return Ok(request); }
    let history = &request[prefix..];
    let mut pinned = request[..prefix].to_vec(); // Instructions and previous summary.
    let first = history.iter().position(|m| matches!(m,Message::User(_)));
    let last = history.iter().rposition(|m| matches!(m,Message::User(_)));
    for index in [first,last].into_iter().flatten() {
        let message=history[index].clone();
        if !pinned.contains(&message) { pinned.push(message); }
    }
    // Complete batches are indivisible even though their representation is text.
    let mut groups: Vec<&[Message]> = Vec::new();
    let (mut start,mut pending)=(0,0usize);
    for (i,message) in history.iter().enumerate() {
        match message {Message::ToolCall {..}=>pending+=1,Message::ToolResult {..}=>pending=pending.saturating_sub(1),_=>{}}
        if pending==0 { groups.push(&history[start..=i]); start=i+1; }
    }
    if start!=history.len() { return Err("Incomplete tool interaction in summary input".into()); }
    for cap in [2048,512,128] {
        for omitted in 0..groups.len() {
            cancel.check()?;
            let mut transcript=format!("Lossy transcript for summarization only; truncated fields are not complete JSON. Older groups omitted: {omitted}.\n");
            for group in &groups[omitted..] {
                for message in *group { transcript.push_str(&line(message,cap)); transcript.push('\n'); }
            }
            let mut candidate=pinned.clone();
            candidate.push(Message::User(transcript));
            if fits(&candidate,model,usage,budget)? { return Ok(candidate); }
        }
    }
    Err("Compaction request cannot fit even after bounded reduction; history preserved".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    struct NeverCall;
    impl Model for NeverCall {
        fn reply(&mut self,_:&[Message],_:&[crate::Tool])->Result<crate::ModelResponse,String> {
            panic!("Preparing input must not call the model")
        }
    }
    fn prepare_chars(request: Vec<Message>, limit: usize) -> Result<Vec<Message>,String> {
        prepare(request,1,&NeverCall,&ContextUsage::default(),&ContextBudget {max_chars:limit},&CancellationToken::default())
    }
    #[test]
    fn normal_request_is_unchanged() {
        let request=vec![Message::System("summarize".into()),Message::User("objective".into())];
        assert_eq!(prepare_chars(request.clone(),100).unwrap(),request);
    }
    #[test]
    fn oversized_unicode_tool_result_is_labelled_text_and_original_is_preserved() {
        let request=vec![Message::System("summarize".into()),Message::User("objective".into()),
            Message::ToolCall {id:"a".into(),name:"read".into(),arguments:"{}".into()},
            Message::ToolResult {id:"a".into(),name:"read".into(),result:Ok("🦀".repeat(10_000))}];
        let reduced=prepare_chars(request.clone(),3000).unwrap();
        assert!(reduced.iter().all(|m|matches!(m,Message::System(_)|Message::User(_))));
        let Some(Message::User(text))=reduced.last() else {panic!()};
        assert!(text.contains("[TRUNCATED]"));
        assert!(text.contains("call a read")); assert!(text.contains("result a read ok"));
        assert!(matches!(&request[3],Message::ToolResult {result:Ok(s),..} if s.chars().count()==10_000));
    }
    #[test]
    fn drops_old_groups_but_keeps_objective_previous_summary_and_latest() {
        let mut request=vec![Message::System("summarize".into()),Message::User("previous summary".into()),Message::User("objective".into())];
        for _ in 0..5 {request.push(Message::Assistant("old".repeat(1000)));}
        request.push(Message::Assistant("LATEST".into()));
        let reduced=prepare(request,2,&NeverCall,&ContextUsage::default(),&ContextBudget {max_chars:300},&CancellationToken::default()).unwrap();
        assert!(reduced.contains(&Message::User("previous summary".into())));
        assert!(reduced.contains(&Message::User("objective".into())));
        assert!(matches!(reduced.last(),Some(Message::User(s)) if s.contains("LATEST") && s.contains("omitted: 6")));
    }
    #[test]
    fn oversized_fixed_input_and_cancellation_fail_safely() {
        assert!(prepare_chars(vec![Message::System("x".repeat(1000)),Message::User("objective".into())],100).is_err());
        let cancel=CancellationToken::default(); cancel.cancel();
        assert_eq!(prepare(vec![],0,&NeverCall,&ContextUsage::default(),&ContextBudget::token_only(),&cancel).unwrap_err(),crate::CANCELLED);
    }
    #[test]
    fn token_budget_also_selects_fallback_without_character_cap() {
        let mut usage=ContextUsage::default(); usage.set_input_budget(Some(800));
        let request=vec![Message::System("summarize".into()),Message::User("objective".into()),
            Message::Assistant("x".repeat(20_000))];
        let reduced=prepare(request,1,&NeverCall,&usage,&ContextBudget::token_only(),&CancellationToken::default()).unwrap();
        assert!(usage.check_request(&NeverCall,&reduced,&[]).unwrap()<=800);
        assert!(matches!(reduced.last(),Some(Message::User(s)) if s.contains("[TRUNCATED]")));
    }
}
