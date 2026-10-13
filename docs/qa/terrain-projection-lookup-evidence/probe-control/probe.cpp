#include <ogr_srs_api.h>
#include <proj.h>
#include <atomic>
#include <chrono>
#include <cstdio>
#include <iomanip>
#include <iostream>
#include <sstream>
#include <string>
#include <thread>
using Clock=std::chrono::steady_clock;
static std::string hex(const std::string& s) {
  std::ostringstream o;
  for(unsigned char c:s)o<<std::hex<<std::setfill('0')<<std::setw(2)<<unsigned(c);
  return o.str();
}
static void logger(void*,int level,const char* message) {
  std::fprintf(stderr,"PROJ_DIAGNOSTIC level=%d message=%s\n",level,message?message:"<NULL>");
}
static std::string database(int& error) {
  PJ_CONTEXT* context=proj_context_create();
  if(!context){error=-1;return {};}
  proj_context_set_enable_network(context,0);
  proj_log_func(context,nullptr,logger);
  const char* value=proj_context_get_database_path(context);
  error=proj_context_errno(context);
  std::string result=value?value:"";
  proj_context_destroy(context);
  return result;
}
int main() {
  int baseline_error=0;
  const auto baseline=database(baseline_error);
  if(baseline.empty()){std::cout<<"{\"baseline_valid\":false,\"context_errno\":"<<baseline_error<<"}\n";return 3;}
  std::atomic<bool> start{false},stop{false};
  std::atomic<unsigned long long> versions{0};
  std::thread other([&] {
    while(!start.load(std::memory_order_acquire))std::this_thread::yield();
    while(!stop.load(std::memory_order_relaxed)) {
      int a=0,b=0,c=0;OSRGetPROJVersion(&a,&b,&c);
      versions.fetch_add(1,std::memory_order_release);
    }
  });
  start.store(true,std::memory_order_release);
  while(versions.load(std::memory_order_acquire)==0)std::this_thread::yield();
  const auto begin=Clock::now();
  unsigned completed=0;int error=0;bool mismatch=false;std::string observed;
  while(completed<2000 && Clock::now()-begin<std::chrono::seconds(10)) {
    observed=database(error);
    if(observed!=baseline){mismatch=true;break;}
    ++completed;
  }
  stop.store(true,std::memory_order_relaxed);other.join();
  const bool pass=!mismatch && completed==2000 && versions.load()>0;
  std::cout<<"{\"baseline_valid\":true,\"required_contexts\":2000,\"completed_contexts\":"<<completed
    <<",\"version_calls\":"<<versions.load()<<",\"elapsed_seconds\":"<<std::chrono::duration<double>(Clock::now()-begin).count()
    <<",\"mismatch\":"<<(mismatch?"true":"false")<<",\"pass\":"<<(pass?"true":"false")
    <<",\"baseline_database_hex\":\""<<hex(baseline)<<"\",\"last_database_hex\":\""<<hex(observed)
    <<"\",\"last_context_errno\":"<<error<<"}\n";
  return pass?0:2;
}
