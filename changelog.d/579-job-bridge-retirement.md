- A closing document removes chat/UI job listeners immediately while retaining
  resource accounting for issued exports and native saves until their actual
  worker ownership ends. Registry-bound retirement prevents old cleanup from
  clearing a newer attachment or releasing reservations merely because a
  session reported an unknown outcome.
